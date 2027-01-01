//! Bash command splitting and permission-check helpers for the agent loop.
//!
//! These helpers are used by [`crate::session::processor::SessionProcessor`]
//! to decide whether a tool invocation needs an interactive permission
//! prompt. They cover:
//!
//! - extracting the resource identifier from tool input JSON,
//! - splitting bash command strings on `&&`/`||`/`;` and newlines so each
//!   sub-command is checked independently,
//! - stripping the `timeout [nnn]` wrapper prefix,
//! - identifying tools that are hardwired to auto-approve (codeindex, team,
//!   task, `AskUserQuestion`), and
//! - driving the interactive permission prompt via the event bus.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, bail};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tracing::debug;
use uuid::Uuid;

use crate::event::{Event, EventBus};
use crate::permission::{PermissionAction, PermissionChecker};
use crate::session::rule_paths::Place;

/// Compile the deny rules of `agent.<agent_name>.permission` (CO-19).
///
/// Only `deny` rules are enforced: an agent entry can narrow what its run may
/// do but never widen the session policy, so a project file cannot use it to
/// grant itself a tool. Allow and ask rules still shape the prompt's
/// capability hints, as before.
///
/// # Returns
/// `None` when the agent has no config entry or the entry has no deny rule.
pub fn agent_deny_checker(
    config: &codemason_config::Config,
    agent_name: &str,
) -> Option<Arc<PermissionChecker>> {
    let rules: Vec<_> = config
        .agent
        .get(agent_name)?
        .permission
        .iter()
        .filter(|rule| rule.action == PermissionAction::Deny)
        .cloned()
        .collect();
    (!rules.is_empty()).then(|| Arc::new(PermissionChecker::new(rules)))
}

/// The rules that an agent's own entries put on its tool calls. They only refuse:
/// nothing here grants a call.
pub struct AgentRules {
    /// The agent's name, for the refusal.
    agent: String,
    /// One checker per place where the agent has rules; any of them can refuse.
    checkers: Vec<Arc<PermissionChecker>>,
    /// Where the agent works: the paths of its calls start there.
    working_dir: std::path::PathBuf,
}

impl std::fmt::Debug for AgentRules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentRules")
            .field("agent", &self.agent)
            .finish_non_exhaustive()
    }
}

impl AgentRules {
    /// The deny rules under `agent.<name>.permission` in `config`, and the rules in
    /// the files of `agent`; `None` if there is no deny rule. In a file the last
    /// match wins, so an `allow` can make an exception to a `deny` before it.
    ///
    /// `working_dir` is where the agent works. Some callers look an agent up by its
    /// name alone, so its files are looked up here if it comes without their rules.
    #[must_use]
    pub fn for_agent(
        config: &codemason_config::Config,
        agent: &crate::agent::AgentInfo,
        working_dir: &std::path::Path,
    ) -> Option<Self> {
        let resolved = if agent.file_rules.is_empty() {
            crate::agent::resolve_agent_with_customs(&agent.name, config, working_dir).ok()
        } else {
            None
        };
        let files = resolved
            .as_deref()
            .unwrap_or(agent)
            .file_rules
            .iter()
            .filter(|rules| rules.iter().any(crate::permission::PermissionRule::is_deny))
            .map(|rules| Arc::new(PermissionChecker::new(rules.clone())));
        let checkers: Vec<_> = agent_deny_checker(config, &agent.name)
            .into_iter()
            .chain(files)
            .collect();
        (!checkers.is_empty()).then(|| Self {
            agent: agent.name.clone(),
            checkers,
            working_dir: working_dir.to_path_buf(),
        })
    }

    /// Whether one of the rules refuses this call; the arguments are those of
    /// [`agent_rules_deny`].
    #[must_use]
    pub fn deny(&self, permission: &str, tool_name: &str, input: &Value) -> bool {
        self.checkers
            .iter()
            .any(|rules| rules_deny(rules, permission, tool_name, input, &self.working_dir))
    }

    /// What the refusal of a call of `tool_name` says.
    #[must_use]
    pub fn refusal(&self, tool_name: &str) -> String {
        let agent = &self.agent;
        format!(
            "Permission denied by the permission rules of agent '{agent}' (its agent file or \
             agent.{agent}.permission) for {tool_name}"
        )
    }
}

/// Whether an agent's deny rules refuse this call (CO-19).
///
/// The resource is resolved as the session checker resolves it: the input's
/// path/command/url field, for `Bash` the name of each sub-command, so a
/// rule denying `rm` refuses `ls && rm -rf x`, and for a multi-file edit
/// every file it writes ([`extract_resources_from_input`]). A relative path starts
/// at the folder of the process; [`AgentRules::deny`] uses the agent's.
pub fn agent_rules_deny(
    rules: &PermissionChecker,
    permission: &str,
    tool_name: &str,
    input: &Value,
) -> bool {
    let here = std::path::Path::new(".");
    rules_deny(rules, permission, tool_name, input, here)
}

/// [`agent_rules_deny`] for an agent that works in `working_dir`.
fn rules_deny(
    rules: &PermissionChecker,
    permission: &str,
    tool_name: &str,
    input: &Value,
    working_dir: &std::path::Path,
) -> bool {
    if permission.is_empty() || permission == "none" {
        return false;
    }
    let resource = extract_resource_from_input(input, tool_name);
    if tool_name == "Bash" {
        split_bash_command(&resource).iter().any(|cmd| {
            rules.check(permission, &extract_command_name(cmd)) == PermissionAction::Deny
        })
    } else {
        call_resources(permission, tool_name, input)
            .iter()
            .any(|resource| {
                let places = resource.places(working_dir);
                check_rules(rules, &resource.permission, &places) == PermissionAction::Deny
            })
    }
}

/// Whether `permission` is about files, so that its resources are paths.
fn is_file_permission(permission: &str) -> bool {
    permission.starts_with("file:")
        || permission == "read"
        || permission == "edit"
        || permission == "write"
}

/// What the `rules` say about a resource. If it stands for two places, the stricter
/// answer counts.
pub(crate) fn check_rules(
    rules: &PermissionChecker,
    permission: &str,
    places: &[Place],
) -> PermissionAction {
    let answers: Vec<_> = places
        .iter()
        .map(|place| rules.check_spellings(permission, &place.spellings))
        .collect();
    [PermissionAction::Deny, PermissionAction::Ask]
        .into_iter()
        .find(|strict| answers.contains(strict))
        .unwrap_or(PermissionAction::Allow)
}

/// Something that a call touches.
pub(crate) struct CallResource {
    /// The permission it needs.
    pub(crate) permission: String,
    /// The resource as the call names it.
    pub(crate) text: String,
    /// Whether it is a file; else it is a search text, for example.
    is_file: bool,
}

impl CallResource {
    /// What the rules judge, for a call made in `working_dir`.
    pub(crate) fn places(&self, working_dir: &std::path::Path) -> Vec<Place> {
        if self.is_file && is_file_permission(&self.permission) {
            crate::session::rule_paths::places(working_dir, &self.text)
        } else {
            vec![Place::of_text(&self.text)]
        }
    }
}

/// Every resource of a call with the permission it needs: `permission`, the one of
/// the tool, except that a file which is only read needs `file:read`.
pub(crate) fn call_resources(
    permission: &str,
    tool_name: &str,
    input: &Value,
) -> Vec<CallResource> {
    let file = |permission: &str, path: &str| CallResource {
        permission: permission.to_string(),
        text: path.to_string(),
        is_file: true,
    };
    let field = |permission: &str, name: &str| {
        let path = input.get(name)?.as_str()?;
        Some(file(permission, path))
    };
    let mut files: Vec<_> = match tool_name {
        "copy_file" => vec![
            field("file:read", "source"),
            field(permission, "destination"),
        ],
        "move_file" => vec![
            field(permission, "source"),
            field(permission, "destination"),
        ],
        "diff_files" => vec![field(permission, "path_a"), field(permission, "path_b")],
        _ => Vec::new(),
    }
    .into_iter()
    .flatten()
    .collect();
    if files.is_empty() {
        let paths = call_paths(input, tool_name);
        files.extend(paths.iter().map(|path| file(permission, path)));
    }
    if tool_name == "pdf_write" {
        let elements = input["content"]["elements"].as_array();
        let pictures = elements.into_iter().flatten();
        let pictures = pictures.filter_map(|element| element["image_path"].as_str());
        files.extend(pictures.map(|path| file("file:read", path)));
    }
    if files.is_empty() {
        files.push(CallResource {
            permission: permission.to_string(),
            text: extract_resource_from_input(input, tool_name),
            is_file: false,
        });
    }
    files
}

/// Every resource a call must be allowed for, one per file it writes.
///
/// `multi_edit` (and its deprecated `multiedit` alias), `patch` and
/// `apply_patch` can write several files in one call. Checking only one of
/// them would let a path rule, the directory denylist or an "Always" grant
/// for the first file cover the rest, so each file is its own resource, the
/// same way each `Bash` sub-command is. The file lists come from the tools'
/// own parsers in `codemason-tools-core`, so they cannot drift from what the
/// tool writes.
///
/// `input` is the tool's JSON input and `tool_name` its registered name.
/// Returns the distinct paths in input order. A call that carries both `path` and
/// `file_path` has two resources: which of them a tool reads differs. For every other
/// tool, or when no path can be read, a single [`extract_resource_from_input`] resource.
pub fn extract_resources_from_input(input: &Value, tool_name: &str) -> Vec<String> {
    let mut resources = call_paths(input, tool_name);
    if resources.is_empty() {
        resources.push(extract_resource_from_input(input, tool_name));
    }
    resources
}

/// The distinct paths of a call; none if it names no file.
fn call_paths(input: &Value, tool_name: &str) -> Vec<String> {
    use codemason_tools_core::{apply_patch, multiedit, patch};
    let paths = match tool_name {
        "multi_edit" | "multiedit" => multiedit::permission_paths(input),
        "patch" => patch::permission_paths(input),
        "apply_patch" => apply_patch::permission_paths(input),
        // These read neither field.
        name if name == "Bash" || name == crate::desk::TOOL || MEMORY_TOOLS.contains(&name) => {
            Vec::new()
        }
        _ => ["path", "file_path", "destination"]
            .iter()
            .filter_map(|field| input.get(field)?.as_str())
            .map(str::to_string)
            .collect(),
    };
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

/// Extract a resource identifier from tool input JSON for permission checks.
///
/// Tries common parameter names (`path`, `file_path`, `destination`,
/// `command`, `url`, `pattern`, `query`) and falls back to the tool name if
/// none are found. `file_path` is the Edit target and `destination` the
/// copy/move write target, so path rules and the directory denylist see the
/// file those tools write instead of `tool:<name>`. The memory tools are the
/// exception: `memory_recall` uses its `query` and the other two always use
/// `tool:<name>`, whatever else the call carries. `Bash` likewise reads only
/// `command`, the one field it executes: a decoy `path` cannot steer the
/// check away from the command (D-02).
pub fn extract_resource_from_input(input: &Value, tool_name: &str) -> String {
    // The memory tools take their resource only from the fields they read, so a
    // call cannot dodge a `deny` (D-02) by adding a `path` or `url` the tool
    // ignores: `memory_recall` searches by `query`, and `memory_store` and
    // `memory_forget` read no resource-like field at all.
    if MEMORY_TOOLS.contains(&tool_name) {
        return match (tool_name, input.get("query").and_then(Value::as_str)) {
            ("memory_recall", Some(query)) => query.to_string(),
            _ => format!("tool:{tool_name}"),
        };
    }
    // Likewise `desk_look` reads only `window`.
    if tool_name == crate::desk::TOOL {
        let window = input.get("window").and_then(Value::as_str);
        return window.map_or_else(|| format!("tool:{tool_name}"), str::to_string);
    }
    // `Bash` executes `command` and nothing else. Reading `path`/`file_path`
    // first let a call carrying an extra, ignored field (e.g. `path: "ls"`)
    // be judged on the decoy while the real command ran unapproved.
    if tool_name == "Bash" {
        return input
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("tool:{tool_name}"));
    }
    input
        .get("path")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("destination"))
        .or_else(|| input.get("command"))
        .or_else(|| input.get("url"))
        .or_else(|| input.get("pattern"))
        .or_else(|| input.get("query"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("tool:{tool_name}"))
}

/// Strip the `timeout [nnn]` prefix from a command string if present.
///
/// The timeout command takes another command as an argument. When evaluating
/// permissions, we need to check the actual command being executed, not the
/// timeout wrapper itself.
///
/// # Examples
///
/// ```ignore
/// // `strip_timeout_prefix` is `pub(crate)`: see the crate's integration tests
/// // for direct invocation.
/// assert_eq!(strip_timeout_prefix("timeout 600 cargo build"), "cargo build");
/// assert_eq!(strip_timeout_prefix("timeout 10 ls -la"), "ls -la");
/// assert_eq!(strip_timeout_prefix("ls -la"), "ls -la");
/// ```
pub fn strip_timeout_prefix(command: &str) -> &str {
    let trimmed = command.trim();

    // Check if the command starts with "timeout"
    if let Some(rest) = trimmed.strip_prefix("timeout") {
        // Must be followed by whitespace
        if rest.starts_with(char::is_whitespace) {
            let rest = rest.trim_start();

            // Next token should be a number (the timeout value)
            if let Some(space_pos) = rest.find(char::is_whitespace) {
                let potential_number = &rest[..space_pos];
                if potential_number.chars().all(|c| c.is_ascii_digit()) {
                    // Found "timeout [nnn] ...", return the rest after the number
                    return rest[space_pos..].trim_start();
                }
            }
        }
    }

    // No timeout prefix found, return original
    trimmed
}

/// Split a bash command string on common delimiters (`&&`, `||`, `;`, newline)
/// to extract individual sub-commands for separate permission checks.
///
/// This handles simple cases but does NOT parse full bash syntax (quotes,
/// heredocs, etc.). It's a best-effort split for permission UX.
#[must_use]
pub fn split_bash_command(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    // Tracks `$( ... )` so a `;` inside a command substitution does not split
    // the outer command into a second, separately-judged sub-command
    // (SEC-codemason-tools-core-002 follow-up, SECTASKS T-021).
    let mut substitution_depth = 0usize;

    // Flush a completed sub-command into `parts` (trim + strip timeout prefix).
    let mut flush = |current: &mut String| {
        let trimmed = current.trim();
        if !trimmed.is_empty() {
            // Strip timeout prefix before adding to parts
            parts.push(strip_timeout_prefix(trimmed).to_string());
        }
        current.clear();
    };

    // True when the last character pushed was backslash-escaped, so a literal
    // `\>` is not mistaken for the `>` of a `>&` redirection.
    let mut prev_escaped = false;

    while let Some(c) = chars.next() {
        let after_escape = std::mem::replace(&mut prev_escaped, false);
        match c {
            // Bash escapes: outside quotes a backslash makes the next character
            // literal; inside double quotes only `$`, backtick, `"`, `\` and
            // newline are escapable; inside single quotes it is literal. Without
            // this, `echo \'; rm x` opened a phantom quote and `rm` was never
            // judged on its own.
            '\\' if !in_single_quote => {
                current.push(c);
                if let Some(&next) = chars.peek()
                    && (!in_double_quote || matches!(next, '$' | '`' | '"' | '\\' | '\n'))
                {
                    chars.next();
                    current.push(next);
                    prev_escaped = true;
                }
            }
            '\'' if !in_double_quote => {
                in_single_quote = !in_single_quote;
                current.push(c);
            }
            '"' if !in_single_quote => {
                in_double_quote = !in_double_quote;
                current.push(c);
            }
            '$' if !in_single_quote && chars.peek() == Some(&'(') => {
                chars.next();
                substitution_depth += 1;
                current.push('$');
                current.push('(');
            }
            // No `!in_double_quote` guard: a `$(` opened inside double quotes
            // (`"$(date)"`) is closed by its `)` inside those same quotes. With
            // the guard the depth stayed at 1 and every later separator was
            // swallowed, hiding the following commands from the permission check.
            ')' if !in_single_quote && substitution_depth > 0 => {
                substitution_depth -= 1;
                current.push(c);
            }
            // The `&` of a redirection (`2>&1`, `<&3`, `&>`, `&>>`) is not a
            // separator; splitting it produced bogus sub-commands such as `1`.
            '&' if (!after_escape && matches!(current.chars().last(), Some('>' | '<')))
                || chars.peek() == Some(&'>') =>
            {
                current.push(c);
            }
            '&' | '|' | ';' | '\n' | '\r'
                if !in_single_quote && !in_double_quote && substitution_depth == 0 =>
            {
                // SEC-011: split on a *single* `&`/`|` too, not only the doubled
                // forms. Previously `ls & rm -rf docs/` stayed one sub-command
                // whose first token (`ls`) was judged safe, so the whole line ran
                // unapproved. `&&`/`||`/`;` consume their second char (when
                // present) and split the same way.
                //
                // A newline is a command separator too: the command runs from a
                // script file (`bash "$SCRIPT_FILE"`), so `ls\nrm -rf docs` is
                // two commands. Treating it as one let the first token hide the
                // second from deny rules, the destructive checkpoint and the
                // per-sub-command permission check.
                if (c == '&' || c == '|') && chars.peek() == Some(&c) {
                    chars.next(); // consume the second character
                }
                flush(&mut current);
            }
            _ => current.push(c),
        }
    }

    // Add the final part
    flush(&mut current);
    // If no delimiters found, return the original command (with timeout stripped)
    if parts.is_empty() {
        vec![strip_timeout_prefix(command).to_string()]
    } else {
        parts
    }
}

/// Extract just the command name (first word) from a bash command string.
/// This is used for permission checking so that "ls -la" matches against "ls" patterns.
#[must_use]
pub fn extract_command_name(command: &str) -> String {
    let trimmed = command.trim();
    // Find the first whitespace, if any
    if let Some(space_pos) = trimmed.find(char::is_whitespace) {
        trimmed[..space_pos].to_string()
    } else {
        trimmed.to_string()
    }
}

/// Permission categories whose tools cannot mutate the workspace.
///
/// A tool that requires one of these - and only these - is read-only: it may
/// read files, consult the code index, reach the network or run a command from
/// the safe-command allowlist, but it cannot change what the next run sees.
/// Used by [`write_capable_tool_names`] to decide whether an unattended run is
/// a read-only explorer or a worker that will write.
pub const READ_ONLY_PERMISSION_CATEGORIES: &[&str] = &[
    "file:read",
    "read",
    "codeindex",
    "codeindex:read",
    "web",
    "web:fetch",
    "web:search",
    "web:read",
    "network",
    "model",
    "model:read",
    "shell:open",
    "memory:read",
    "spec:read",
    "skill:read",
    // Version-control and forge READ surfaces. These read the working tree or
    // a remote API and never mutate either, so a sub-agent offered only these
    // stays a read-only explorer. Omitting them classified `git_status`,
    // `github_list_issues`, `gitlab_list_pipelines` and friends as
    // write-capable and handed a pure inspection run the YOLO write scope.
    "git:read",
    "github:read",
    "gitlab:read",
    // Non-mutating scheduling and coordination surfaces: `scheduled_list` reads the
    // schedule, `list_agents` reads the sub-agent table, and the team read
    // tools (task list, mailbox read, team memory read) never write. The
    // mutating team categories (`team:manage`, `team:communicate`) stay
    // write-capable, as does `team:tasks` - `team_task_claim` and
    // `team_task_complete` share it with the read-only `team_task_list`.
    "scheduled:read",
    "agent:read",
    "team:read",
    // A look at a window that the person shares.
    crate::desk::TOOL,
    // `TaskList`/`TaskGet` (the session task tracker) and the read-only
    // plan-mode and system introspection tools. `task` is declared by all four
    // `Task*` tools; three of them only read the session task list, and the
    // mutating `TaskCreate`/`TaskUpdate` are separately permission-gated by the
    // tracker itself.
    "task",
    // `model_info` is covered by `model`; `mf_version` / `mf_cache_clear` are
    // host introspection and must not be read as workspace writes.
    "system",
];

/// Return `true` when a tool whose declared permission category is `category`
/// can mutate the workspace, the configuration or the repository.
///
/// This is the "write permission" question the automatic sub-agent YOLO scope
/// asks (`docs/plans/subagent-yolo-scope.md`). It is answered pessimistically:
/// a category the read-only set does not name is WRITE-capable, and an empty
/// category or `none` (a tool the permission layer never consults) is
/// write-capable too, because an uncategorised tool bypasses the permission
/// layer entirely (see `test_agent_permission_taxonomy`).
#[must_use]
pub fn is_write_capable_permission_category(category: &str) -> bool {
    !READ_ONLY_PERMISSION_CATEGORIES.contains(&category)
}

/// The names of the tools in this run that can mutate the workspace.
///
/// Resolved once per turn from the run's own resolved tool surface and cached
/// beside the tool definitions, because the answer is a property of the run,
/// not of a call: a sub-agent that can write at all gets the automatic YOLO
/// scope, and every name it may call is in the set it was offered.
///
/// `exposed` is the run's model-facing surface; a name that reaches dispatch
/// without appearing in it (an alias, a tool added to the registry mid-run) is
/// resolved through `registry_lookup` so the set never claims a run is
/// read-only when it can in fact write.
#[must_use]
pub fn write_capable_tool_names<'a, I, F>(
    exposed: I,
    registry_lookup: F,
) -> std::collections::HashSet<String>
where
    I: IntoIterator<Item = &'a str>,
    F: Fn(&str) -> Option<&'a str>,
{
    exposed
        .into_iter()
        .filter(|name| {
            let category = registry_lookup(name).unwrap_or(name);
            is_write_capable_permission_category(category)
        })
        .map(std::string::ToString::to_string)
        .collect()
}

/// Return `true` if the tool is hardwired to auto-approve (no interactive
/// prompt). Covers codeindex tools, team tools, sub-agent tools
/// (`new_agent`, `cancel_agent`, `list_agents`, `wait_agents`,
/// `agent_complete`), the four `Task*` tools (T-011, FR-017),
/// `AskUserQuestion`, the three structured-memory tools and the
/// read-only introspection tools (`model_info`, `codemason_info`, `tool_info`,
/// `commands_info`, `autofix_status`).
///
/// The memory tools are auto-approved because a prompt defeats their purpose.
/// They write to codemason's own SQLite store, never to the user's working
/// tree, so they cannot corrupt a checkout; and they are called *while the
/// agent works*, so an interactive prompt on each call either interrupts the
/// user for a note they will not read until later or - on the 120-second
/// timeout, which counts as denial - silently discards the memory the model
/// was trying to preserve. Before this list named them, `memory_store`
/// declared `file:write` and reached the prompt on every call, which is why
/// memories were almost never written. Deleting across projects is not covered
/// by that reasoning: it needs the operator switch and an explicit
/// `cross_project: true` in the call itself (see `MEMORY_TOOLS`).
pub fn is_hardwired_auto_approved_tool(tool_name: &str) -> bool {
    is_hardwired_codeindex_tool(tool_name)
        || tool_name.starts_with("team_")
        || AUTO_APPROVED_AGENT_TOOLS.contains(&tool_name)
        || TASK_TOOLS.contains(&tool_name)
        || MEMORY_TOOLS.contains(&tool_name)
        || tool_name == "AskUserQuestion"
        || tool_name == "model_info"
        || tool_name == "codemason_info"
        || tool_name == "autofix_status"
        || tool_name == "tool_info"
        || tool_name == "commands_info"
        // They change nothing outside the editor, where a person decides.
        || is_editor_tool(tool_name)
}

/// Return `true` for the read-only codeindex tools that are always allowed
/// regardless of skill restrictions.
pub fn is_hardwired_codeindex_tool(tool_name: &str) -> bool {
    const AUTO_APPROVED_CODEINDEX_TOOLS: &[&str] = &[
        "codeindex_search",
        "codeindex_symbols",
        "codeindex_references",
        "codeindex_dependencies",
        "codeindex_status",
        "codeindex_reindex",
    ];
    AUTO_APPROVED_CODEINDEX_TOOLS.contains(&tool_name)
}

/// The four task tools (FR-017), by their FR-023 `after` spellings.
///
/// A `"task_"` **prefix** test used to stand in for this list. It admitted any
/// name starting with those five characters and named a retired spelling while
/// doing so, so the rename (spec `uniformtools`) replaced it with the explicit
/// set the registry actually registers.
const TASK_TOOLS: &[&str] = &["TaskCreate", "TaskGet", "TaskList", "TaskUpdate"];

/// The structured-memory tools that are always auto-approved, by their
/// registered names.
///
/// An explicit list rather than a `memory_` prefix test, for the reason given
/// on [`TASK_TOOLS`]: a prefix would auto-approve any future tool that happens
/// to start with those seven characters, including one that does write the
/// working tree. All three are listed: they touch codemason's own SQLite store
/// and never the user's working tree.
///
/// Why that stays true for the destructive one: `memory_forget` is only
/// auto-approved because the reach of its deletion is bounded by the tool
/// itself, not by the prompt. It deletes within the session's project by
/// default, and it leaves that scope only when the operator has set
/// `memory.cross_project.enabled` *and* the call itself passes
/// `cross_project: true` - the flag is in the tool schema, so the widened
/// delete is visible in the call record rather than inherited from config. A
/// `true` flag without the switch is refused, so no call reaches every
/// project by accident. Anything wider than that would need a prompt, and this
/// list would have to lose the entry.
///
/// Auto-approval skips only the prompt: an explicit `deny` rule that matches a
/// memory call still refuses it (owner decision D-02), checked in
/// [`check_permission_with_prompt`] just before the hardwired approval.
const MEMORY_TOOLS: &[&str] = &["memory_store", "memory_recall", "memory_forget"];

const AUTO_APPROVED_AGENT_TOOLS: &[&str] = &[
    "new_agent",
    "cancel_agent",
    "list_agents",
    "wait_agents",
    "agent_complete",
];

/// Interactive tools (subagent reliability fix): tools whose execution waits
/// on a live user attached to the session. Sub-agent runs (background, scheduled,
/// server, forked skill) have no attached user, so these are filtered from
/// the tool surface and denied at dispatch - an unanswered interactive
/// dialog would otherwise block the sub-agent run until the watchdog.
///
/// `trigger_add` is here because a trigger rule outlives the run that makes
/// it and launches unattended runs of its own, so it needs a user's
/// approval; a sub-agent's automatic approval scope would otherwise let a
/// run (including a fired trigger's own run) plant rules unseen.
///
/// The three `workflow_*` tools ([`EDITOR_TOOLS`]) are here because they talk
/// to the editor of the person who chats: nobody sees what an unattended run
/// puts there.
pub const INTERACTIVE_TOOLS: &[&str] = &[
    "AskUserQuestion",
    "trigger_add",
    "workflow_read",
    "workflow_draft",
    "workflow_propose",
];

/// The tools that hand a workflow to the editor of the desktop app. Only an
/// agent that a person chats with there, and whose tools run on this computer,
/// has them ([`editor_tools_withheld`]).
pub const EDITOR_TOOLS: &[&str] = &["workflow_read", "workflow_draft", "workflow_propose"];

/// Return `true` when `tool_name` is one of the [`EDITOR_TOOLS`].
pub fn is_editor_tool(tool_name: &str) -> bool {
    EDITOR_TOOLS.contains(&tool_name)
}

/// Whether a session whose tools run on `backend` goes without the
/// [`EDITOR_TOOLS`]: every backend but `Local`, and any turn inside
/// [`without_editor_tools`]. Sub-agents are covered by [`INTERACTIVE_TOOLS`].
pub fn editor_tools_withheld(backend: codemason_config::ExecutionBackendKind) -> bool {
    backend != codemason_config::ExecutionBackendKind::Local || is_turn_of_server()
}

/// Whether this runs inside [`without_editor_tools`].
pub(crate) fn is_turn_of_server() -> bool {
    NO_EDITOR_TOOLS.try_with(|()| ()).is_ok()
}

/// Return `true` when `tool_name` waits on live user interaction and must
/// be denied in sub-agent runs ([`INTERACTIVE_TOOLS`]).
pub fn is_interactive_tool(tool_name: &str) -> bool {
    INTERACTIVE_TOOLS.contains(&tool_name)
}

/// Return `true` when a tool call runs under the **automatic sub-agent YOLO
/// scope** - the scope a write-capable unattended run gets regardless of the
/// global `/yolo` flag.
///
/// A run is a sub-agent (it is `agent.mode == Subagent`: spawned by
/// `new_agent`, `/spawn`, a scheduled job or the server) and the tool it is calling can
/// write ([`is_write_capable_permission_category`]). Such a run has no attached
/// user to answer a prompt, so the prompt is the failure mode, not the
/// safeguard: it would stall until the watchdog, and the run would be lost.
///
/// The scope is deliberately narrower than [`codemason_config::yolo::is_enabled`]:
///
/// - it never reaches the primary session, because the caller gates it on the
///   run being a sub-agent;
/// - it never covers a read-only tool, so `explore` sub-agents - and every read
///   a write-capable sub-agent makes - stay under the ordinary policy;
/// - it suppresses only the interactive prompt. The loop tool-set restriction,
///   the path guards, the 7-layer bash `is_safe_command` stage the permission
///   layer runs *before* the prompt, the tool-repeat guard and every
///   pre-tool hook still apply, and a forced destructive-action checkpoint
///   still prompts (FR-024). That is the same containment the process-wide
///   `/yolo` flag already has in this position, so a sub-agent can never widen
///   it.
#[must_use]
#[allow(clippy::implicit_hasher)]
pub fn subagent_yolo_bypasses_prompt(
    agent_is_subagent: bool,
    write_capable_tools: &std::collections::HashSet<String>,
    tool_name: &str,
) -> bool {
    agent_is_subagent && write_capable_tools.contains(tool_name)
}

/// Destructive tool names (FR-015, T-010): tool calls that irreversibly
/// mutate the workspace or protected state and therefore require a
/// destructive-action checkpoint before they execute. Deletion, config
/// writes, dependency installation, and destructive git operations are all
/// marked here; the checkpoint layer (`SessionProcessor` tool dispatch)
/// consults [`is_destructive_tool`] before every permission check.
pub const DESTRUCTIVE_TOOLS: &[&str] = &[
    // Deletion
    "rm",
    // Config writes (codemason.json and agent/config state)
    "config_write",
    "config_save",
    // Dependency installation
    "npm_install",
    "cargo_install",
];

/// Destructive git tool names (T-010). The destructive variants are keyed
/// on the request flags carried in the resource string - `git_push` only
/// with `--force`, `git_reset` only for hard modes, `git_stash` only for
/// drop/clear - so read-only git workflows are not blocked.
pub const DESTRUCTIVE_GIT_TOOLS: &[&str] = &[
    "git_push",
    "git_reset",
    "git_checkout",
    "git_stash",
    "git_tag",
    "git_merge",
    "git_cherry_pick",
    "git_commit",
    "git_clone",
];

/// Bash command prefixes that count as destructive actions for the
/// checkpoint layer (T-010): deletion, destructive git sub-commands, config
/// writes, and dependency installation. Package/build commands (cargo test,
/// npm run, ...) stay on the normal permission path.
pub const BASH_DESTRUCTIVE_COMMANDS: &[&str] = &[
    // Deletion (the safe-command allowlist already excludes rm; the
    // checkpoint additionally intercepts it when a loop runs).
    "rm",
    "rmdir",
    "shred",
    // Destructive git sub-commands (checkpointed even under the `git`
    // safe-command allowlist).
    "git push --force",
    "git push -f",
    "git reset --hard",
    "git checkout -- .",
    "git stash drop",
    "git tag -d",
    "git branch -D",
    // Config writes
    "codemason config",
    // Dependency installation
    "cargo install",
    "npm install",
    "yarn add",
    "pnpm add",
];

/// Whether a tool call performs a destructive action (FR-015, T-010).
///
/// Consulted by the checkpoint layer with the parsed tool input. Deletion
/// (`rm`), config writes, dependency installation, and destructive git
/// operations are marked; destructive git variants are keyed on the request
/// flags (`git_push` only with `force`, `git_reset` only for hard modes, so
/// read-only git workflows are not blocked). `false` when the call is not
/// destructive and the normal permission path applies unchanged. `Bash` is
/// special-cased: its sub-commands are scanned for destructive command
/// prefixes.
///
/// # An unrecognised name is non-destructive (FR-028)
///
/// A stored `MessagePart::ToolCall` recorded before the rename carries the
/// spelling it was written with, and FR-028 replays it verbatim, so this
/// function is handed names this build does not register. The answer for such a
/// name is `false`: the classifier may not invent a mapping the dispatch path
/// does not have, and it must not fail. That also covers a retired spelling -
/// `bash` is an *unrecognised* name now, and only `Bash` reaches the shell
/// branch.
///
/// Do not "tidy up" this to answer `true` for an unknown name, and do not merge
/// it with `is_destructive_git_invocation`'s `_ => true` arm: the inner
/// wildcard is reachable only for a name already in [`DESTRUCTIVE_GIT_TOOLS`],
/// where defaulting to destructive is the safe direction for a checkpoint. The
/// outer answer must be `false`, or every unknown stored name becomes
/// destructive. `crates/codemason-agent/tests/test_fr028_state_survival.rs` case 9
/// pins the distinction.
pub fn is_destructive_tool(tool_name: &str, input: &Value) -> bool {
    if DESTRUCTIVE_TOOLS.contains(&tool_name) {
        return true;
    }
    if DESTRUCTIVE_GIT_TOOLS.contains(&tool_name) {
        return is_destructive_git_invocation(tool_name, input);
    }
    if tool_name == "Bash" {
        let command = input.get("command").and_then(Value::as_str).unwrap_or("");
        return bash_has_destructive_command(command);
    }
    false
}

/// Whether one git tool invocation is destructive (T-010), keyed on the
/// request flags in the tool input JSON.
fn is_destructive_git_invocation(tool_name: &str, input: &Value) -> bool {
    match tool_name {
        "git_push" => input.get("force").and_then(Value::as_bool).unwrap_or(false),
        "git_reset" => {
            matches!(
                input.get("mode").and_then(Value::as_str),
                Some("hard") | Some("keep")
            )
        }
        "git_checkout" => {
            input.get("paths").is_some()
                || input.get("force").and_then(Value::as_bool).unwrap_or(false)
        }
        "git_stash" => {
            matches!(
                input.get("action").and_then(Value::as_str),
                Some("drop") | Some("clear")
            )
        }
        "git_tag" => {
            matches!(input.get("action").and_then(Value::as_str), Some("delete"))
        }
        // Merge/cherry-pick always rewrite or create history and count as
        // destructive for the checkpoint layer.
        _ => true,
    }
}

/// Whether one bash sub-command is destructive (best-effort word-boundary
/// match against [`BASH_DESTRUCTIVE_COMMANDS`], mirroring the
/// `is_safe_command` prefix logic).
fn bash_is_destructive(sub_command: &str) -> bool {
    BASH_DESTRUCTIVE_COMMANDS.iter().any(|pattern| {
        sub_command == *pattern
            || sub_command
                .strip_prefix(pattern)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

/// Whether a bash command string contains a destructive sub-command
/// (FR-015, T-010). Best-effort, mirroring the permission layer's bash
/// splitting: the command is split on `&&`/`||`/`;` and each sub-command is
/// checked against [`BASH_DESTRUCTIVE_COMMANDS`].
pub fn bash_has_destructive_command(command: &str) -> bool {
    split_bash_command(command)
        .iter()
        .any(|sub| bash_is_destructive(sub))
}

/// The denial observation text appended to the model's context when a
/// destructive-action checkpoint is denied (timeout or user refusal).
pub fn checkpoint_reason(tool_name: &str, resource: &str) -> String {
    format!(
        "checkpoint denied: destructive action '{tool_name}' on '{resource}' was \
         not approved - a human-approval checkpoint protects destructive \
         actions (file deletion, config writes, dependency installation, \
         destructive git) for this loop. Continue without performing the \
         destructive action, or ask the user to approve it manually."
    )
}

/// Test-only re-export of [`checkpoint_reason`]: integration tests live in a
/// separate crate and cannot reach the `pub(crate)` helper directly.
#[doc(hidden)]
pub fn checkpoint_reason_for_test(tool_name: &str, resource: &str) -> String {
    checkpoint_reason(tool_name, resource)
}

/// Test-only re-export of [`is_destructive_tool`]: integration tests live in
/// a separate crate and cannot reach the `pub(crate)` helper directly.
#[doc(hidden)]
pub fn is_destructive_tool_for_test(tool_name: &str, input: &Value) -> bool {
    is_destructive_tool(tool_name, input)
}

/// Test-only re-export of [`extract_resource_from_input`]: integration tests
/// live in a separate crate and cannot reach the `pub(crate)` helper directly.
#[doc(hidden)]
pub fn extract_resource_from_input_for_test(input: &Value, tool_name: &str) -> String {
    extract_resource_from_input(input, tool_name)
}

/// Test-only re-export of [`is_hardwired_auto_approved_tool`]: integration
/// tests live in a separate crate and cannot reach the `pub(crate)` helper.
#[doc(hidden)]
pub fn is_hardwired_auto_approved_tool_for_test(tool_name: &str) -> bool {
    is_hardwired_auto_approved_tool(tool_name)
}

tokio::task_local! {
    /// The tool call the permission checks of the current dispatch are for
    /// (see [`check_permission_for_call`]); a prompt attaches it to its
    /// `PermissionRequested` event so a frontend can preview the call.
    static PERMISSION_CALL: codemason_types::event::PermissionToolCall;
}

tokio::task_local! {
    /// The note of [`with_question_note`].
    static QUESTION_NOTE: Option<String>;
}

tokio::task_local! {
    /// Set while nobody is there to answer a prompt (see
    /// [`without_permission_prompts`]).
    static NO_PERMISSION_PROMPTS: ();
}

tokio::task_local! {
    /// Set during a turn that a client of the HTTP server asked for (see
    /// [`without_editor_tools`]).
    static NO_EDITOR_TOOLS: ();
}

tokio::task_local! {
    /// Where the permission checks of the current dispatch report the
    /// decisions the activity log records (see [`with_permission_log`]).
    static PERMISSION_LOG: Option<PermissionDecisionSink>;
}

/// One permission decision the activity log records (FR-005): an answered or
/// timed-out prompt, or a refusal by policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDecisionRecord {
    /// The tool the decision applies to.
    pub tool: String,
    /// Who decided: the operator at a prompt, or policy (a rule, the
    /// denylist, a prompt's timeout, or a prompt refused inside
    /// [`without_permission_prompts`]).
    pub principal: codemason_types::activity::Principal,
    /// The boundary the tool would cross.
    pub boundary: codemason_types::activity::BoundaryTarget,
    /// Whether the call was allowed.
    pub granted: bool,
}

/// Receives the [`PermissionDecisionRecord`]s of a dispatch.
pub type PermissionDecisionSink = Arc<dyn Fn(PermissionDecisionRecord) + Send + Sync>;

/// Run `check` (one or more [`check_permission_with_prompt`] calls) with
/// `sink` receiving the decisions worth an activity-log entry. `None` records
/// nothing.
///
/// A decision that lets a call through without asking (an allow rule,
/// auto-approve, YOLO, a hardwired tool) is not reported: the tool-call event
/// already says the call ran, and one more entry per call would double the
/// log for no new fact.
pub async fn with_permission_log<F: std::future::Future>(
    sink: Option<PermissionDecisionSink>,
    check: F,
) -> F::Output {
    PERMISSION_LOG.scope(sink, check).await
}

/// The sandbox boundary a permission category crosses, for the activity log.
#[must_use]
pub fn boundary_for_permission(permission: &str) -> codemason_types::activity::BoundaryTarget {
    use codemason_types::activity::BoundaryTarget;
    let family = permission.split(':').next().unwrap_or(permission);
    match family {
        "file" | "read" | "edit" | "write" => BoundaryTarget::FileSystem,
        "bash" | "shell" => BoundaryTarget::Shell,
        "network" | "web" => BoundaryTarget::Network,
        "mcp" => BoundaryTarget::Mcp,
        _ => BoundaryTarget::Other(permission.to_string()),
    }
}

/// Report one decision to the dispatch's sink, when it has one.
pub(crate) fn log_decision(
    tool_name: &str,
    permission: &str,
    principal: codemason_types::activity::Principal,
    granted: bool,
) {
    // Outside a dispatch (a test, a direct check) no sink is scoped, and the
    // decision simply goes unrecorded.
    if let Ok(Some(sink)) = PERMISSION_LOG.try_with(Clone::clone) {
        sink(PermissionDecisionRecord {
            tool: tool_name.to_string(),
            principal,
            boundary: boundary_for_permission(permission),
            granted,
        });
    }
}

/// Run `check` (a [`check_permission_with_prompt`] call) for the tool call
/// `call`: any prompt it raises carries `call`, the call's id, name and the
/// input it will run with, in its `PermissionRequested` event.
///
/// # Errors
///
/// Returns what `check` returns.
pub async fn check_permission_for_call<F>(
    call: codemason_types::event::PermissionToolCall,
    check: F,
) -> Result<PermissionAction>
where
    F: std::future::Future<Output = Result<PermissionAction>>,
{
    PERMISSION_CALL.scope(call, check).await
}

/// Run `fut` so that its permission prompts also show `note`, for something that
/// the call itself does not hold.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
pub async fn with_question_note<F: std::future::Future>(note: Option<String>, fut: F) -> F::Output {
    QUESTION_NOTE.scope(note, fut).await
}

/// The note of the [`with_question_note`] around the caller.
pub(crate) fn question_note() -> Option<String> {
    let note = QUESTION_NOTE.try_with(Clone::clone).ok(); // INTENTIONAL: unset means no note
    note.flatten()
}

/// Run `fut` with nobody to answer permission prompts: a
/// [`check_permission_with_prompt`] call that would ask is refused at once,
/// and no request is published. Rules, `--yes` and YOLO mode decide as they
/// do elsewhere.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
/// Two prompts do not go through that check and are still raised: the one of
/// [`check_tool_repeat_guard`], and the `team_spawn` override for a teammate
/// prompt that lists several work items.
pub async fn without_permission_prompts<F: std::future::Future>(fut: F) -> F::Output {
    NO_PERMISSION_PROMPTS.scope((), fut).await
}

/// Run the turn `fut` without the [`EDITOR_TOOLS`]: they are not offered, and a
/// call is refused. For a turn that nobody at the desktop app asked for but that
/// runs in its process, as those of the HTTP server do after `/webapi enable`.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
pub fn without_editor_tools<F: std::future::Future>(
    fut: F,
) -> impl std::future::Future<Output = F::Output> {
    // Boxed, because the future of a turn is large.
    NO_EDITOR_TOOLS.scope((), Box::pin(fut))
}

/// Drive one interactive permission prompt: publish a
/// `PermissionRequested` event and wait for the matching
/// `PermissionReplied` event up to `timeout_secs`; a timeout counts as
/// denial (FR-015: the intervention defaults to the safe choice). Inside
/// [`without_permission_prompts`] it denies without asking.
///
/// "Always" grants recorded via the reply are stored permanently on the
/// checker, for the `places` that `resource` stands for.
async fn prompt_for_permission(
    checker: &Arc<parking_lot::RwLock<PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    permission: &str,
    resource: &str,
    tool_name: &str,
    timeout_secs: u64,
    places: &[Place],
) -> Result<PermissionAction> {
    if NO_PERMISSION_PROMPTS.try_with(|()| ()).is_ok() {
        log_decision(
            tool_name,
            permission,
            codemason_types::activity::Principal::Policy,
            false,
        );
        return Ok(PermissionAction::Deny);
    }

    let request_id = Uuid::new_v4().to_string();
    let mut rx = event_bus.subscribe();

    let mut description = format!("{tool_name}: {resource}");
    if let Some(note) = question_note() {
        description.push('\n');
        description.push_str(&note);
    }

    // Publish request.
    event_bus.publish(Event::PermissionRequested {
        session_id: session_id.to_string(),
        request_id: request_id.clone(),
        permission: permission.to_string(),
        description,
        options: vec![],
        // The call this check runs for, when the dispatch said
        // (`check_permission_for_call`).
        tool_call: PERMISSION_CALL.try_with(Clone::clone).ok(),
        // The real wait: a forced checkpoint uses the configurable
        // `checkpoint_timeout_secs`, not the ordinary 120 s (D-06).
        timeout_secs: Some(timeout_secs),
    });

    let timeout = tokio::time::Duration::from_secs(timeout_secs);
    let deadline = tokio::time::Instant::now() + timeout;

    loop {
        // A zero remaining timeout resolves `tokio::time::timeout` to `Err`
        // on the first pass, so no separate deadline check is needed here.
        let recv_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());

        match tokio::time::timeout(recv_timeout, rx.recv()).await {
            Ok(Ok(Event::PermissionReplied {
                session_id: reply_session,
                request_id: rid,
                allowed,
                decision,
                ..
            })) if rid == request_id => {
                // SEC-codemason-server-007 (SECTASKS T-064): bind the reply to the
                // session that owns this pending request. Request ids are
                // broadcast on `/events` and the session SSE stream, so without
                // this check any caller that observed one could forge an
                // approval for another session. A mismatched session is ignored
                // (we keep waiting rather than treating it as a decision).
                if reply_session != session_id {
                    tracing::warn!(
                        request_id = %request_id,
                        claimed = %reply_session,
                        awaiting = %session_id,
                        "ignoring permission reply for a different session"
                    );
                    continue;
                }
                // If user chose 'Always', record the grant.
                log_decision(
                    tool_name,
                    permission,
                    codemason_types::activity::Principal::Operator,
                    allowed,
                );
                if allowed && decision == crate::permission::PermissionDecision::Always {
                    let mut c = checker.write();
                    for spelling in places.iter().filter_map(|place| place.spellings.first()) {
                        c.record_always(permission, spelling.text());
                    }
                    debug!(
                        "Recorded always-grant for permission={permission}, resource={resource}"
                    );
                }
                return Ok(if allowed {
                    PermissionAction::Allow
                } else {
                    PermissionAction::Deny
                });
            }
            Ok(Err(RecvError::Lagged(_))) => {
                // Idle-CPU fix: yield briefly so a lagged subscriber resyncs
                // without pinning a core (see the main prompt loop below).
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Ok(Err(_)) => {
                bail!("Event bus closed during permission check");
            }
            Err(_) => {
                // Timeout counts as denial (FR-015).
                debug!("Permission request timeout for {tool_name}");
                // Nobody answered: the safe default decided, not a person.
                log_decision(
                    tool_name,
                    permission,
                    codemason_types::activity::Principal::Policy,
                    false,
                );
                return Ok(PermissionAction::Deny);
            }
            _ => continue,
        }
    }
}

/// Tools that are always available to an agent even when a skill's
/// `allowed_tools` list is being enforced. These are essential control and
/// introspection tools that must not be removed from the LLM's tool list.
pub const SKILL_ALWAYS_ALLOWED_TOOLS: &[&str] = &[
    "think",
    "AskUserQuestion",
    "agent_complete",
    "model_info",
    "codemason_info",
    "tool_info",
    "commands_info",
];

/// Check permission for a tool execution, prompting the user if necessary.
///
/// Returns `Allow` or `Deny`. If the policy says `Ask`, this publishes a
/// `PermissionRequested` event and waits for a user reply up to the
/// checkpoint timeout; a timeout is treated as denial. Inside
/// [`without_permission_prompts`] it returns `Deny` instead of asking.
///
/// `auto_approve` distinguishes the plain auto-approve flag from a loop
/// destructive-action checkpoint (FR-015, FR-024, T-010):
///
/// - `Some(true)` - the plain `--yes`/autopilot auto-approval path: prompts
///   are answered automatically and `Allow` is returned without prompting.
/// - `Some(false)` - interactive mode: a `Deny` verdict denies without
///   prompting and an `Ask` verdict prompts the user with the standard
///   120-second timeout.
/// - `None` - a loop run with checkpoints enabled: `checkpoint_forced` is
///   `true` for destructive calls and forces the human-approval prompt
///   with the reply window controlled by `checkpoint_timeout_secs`, even
///   under allow rules and in auto-approve mode.
///
/// # Errors
///
/// Returns an error if the event bus closes during the wait.
pub async fn check_permission_with_prompt(
    checker: &Arc<parking_lot::RwLock<PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    permission: &str,
    resource: &str,
    tool_name: &str,
    auto_approve: Option<bool>,
    canonical_cache: Option<&codemason_tools_core::CanonicalPathCache>,
    checkpoint_forced: bool,
    checkpoint_timeout_secs: u64,
    // Spec `openhands` T-015 (FR-006, FR-017): `true` when the LLM security
    // analyzer returned an `allow` verdict for this call. Applied only at the
    // bare-`Ask` prompt below, so it can satisfy a rule-less request but never
    // override an explicit policy `Deny`, the directory denylist, or a forced
    // destructive-action checkpoint (all decided earlier in this function).
    security_approved: bool,
    // `true` when this call runs under the automatic sub-agent YOLO scope: a
    // write-capable tool in an unattended sub-agent run
    // ([`subagent_yolo_bypasses_prompt`]). The caller resolves both halves, so
    // this flag is the whole question and the prompt path below does not have
    // to know what a sub-agent is.
    subagent_yolo: bool,
    // The calling session's working directory (spec MULTISESSION M6): the
    // `file:read` auto-grant covers files under it, not under the process
    // cwd, so a session in another project is judged against its own tree.
    working_dir: &std::path::Path,
) -> Result<PermissionAction> {
    let resource = CallResource {
        permission: permission.to_string(),
        text: resource.to_string(),
        is_file: true,
    };
    check_resource_with_prompt(
        checker,
        event_bus,
        session_id,
        &resource,
        tool_name,
        auto_approve,
        canonical_cache,
        checkpoint_forced,
        checkpoint_timeout_secs,
        security_approved,
        subagent_yolo,
        working_dir,
    )
    .await
}

/// [`check_permission_with_prompt`] for a resource of [`call_resources`], which
/// knows whether it is a file.
pub(crate) async fn check_resource_with_prompt(
    checker: &Arc<parking_lot::RwLock<PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    resource: &CallResource,
    tool_name: &str,
    auto_approve: Option<bool>,
    canonical_cache: Option<&codemason_tools_core::CanonicalPathCache>,
    checkpoint_forced: bool,
    checkpoint_timeout_secs: u64,
    security_approved: bool,
    subagent_yolo: bool,
    working_dir: &std::path::Path,
) -> Result<PermissionAction> {
    // Short-circuit if --yes / --no-prompt flag is set. A forced
    // destructive-action checkpoint (FR-015) suppresses this: auto-approval
    // may answer prompts automatically, but loop checkpoints are still
    // enforced (FR-024).
    if auto_approve == Some(true) && !checkpoint_forced {
        return Ok(PermissionAction::Allow);
    }

    // YOLO mode bypasses interactive permission prompts for all tools. A
    // forced destructive-action checkpoint still applies (FR-024).
    //
    // The automatic sub-agent YOLO scope is narrower and is applied at the
    // bare-`Ask` prompt below instead: it skips only the prompt, so the
    // directory denylist and an explicit policy `Deny` still refuse the call
    // (docs/howtos/permissions.md, "Only the prompt is skipped").
    if codemason_config::yolo::is_enabled() && !checkpoint_forced {
        return Ok(PermissionAction::Allow);
    }

    // Before the rules are locked: this asks the file system.
    let places = resource.places(working_dir);
    let (permission, resource) = (resource.permission.as_str(), resource.text.as_str());

    // Codeindex tools, team tools, task_* tools and the other hardwired
    // helpers never trigger interactive permission prompts - but they skip
    // only the prompt, not an explicit `deny` rule (owner decision D-02,
    // audit AG3-06): whoever writes a deny that matches one of them means it.
    // Only `Deny` is honoured here; `Ask` (no rule) still falls through to the
    // hardwired approval, so they never prompt.
    if is_hardwired_auto_approved_tool(tool_name) {
        if check_rules(&checker.read(), permission, &places) == PermissionAction::Deny {
            log_decision(
                tool_name,
                permission,
                codemason_types::activity::Principal::Policy,
                false,
            );
            return Ok(PermissionAction::Deny);
        }
        return Ok(PermissionAction::Allow);
    }

    // FR-004/FR-017: Check the rules (dir_lists + PermissionChecker) before
    // the file:read auto-grant below. They resolve the path themselves
    // (`CallResource::places`): a rule is about a file, not about how it is
    // written.
    //
    // FR-015 (T-010): a forced destructive-action checkpoint suppresses the
    // allowlist auto-approve so the request reaches the checkpoint prompt.
    if is_file_permission(permission) && !checkpoint_forced {
        use codemason_config::dir_lists::{get_compiled_allowlist, get_compiled_denylist};

        // The lists of the process, unless the checker brings its own.
        let own = checker.read().own_lists();
        let (denied, allowed) = match &own {
            Some(own) => (
                places
                    .iter()
                    .any(|place| place.is_denied(&own.dirs.denylist)),
                places
                    .iter()
                    .all(|place| place.is_allowed(&own.dirs.allowlist)),
            ),
            None => {
                let (denylist, allowlist) = (get_compiled_denylist(), get_compiled_allowlist());
                (
                    places.iter().any(|place| place.is_denied(&denylist)),
                    places.iter().all(|place| place.is_allowed(&allowlist)),
                )
            }
        };

        // Denylist takes precedence - immediately reject
        if denied {
            log_decision(
                tool_name,
                permission,
                codemason_types::activity::Principal::Policy,
                false,
            );
            return Ok(PermissionAction::Deny);
        }

        // Allowlist - immediately approve
        if allowed {
            return Ok(PermissionAction::Allow);
        }
    }

    // Check PermissionChecker.
    let action = check_rules(&checker.read(), permission, &places);

    match action {
        PermissionAction::Allow | PermissionAction::Deny => {
            // FR-015 (T-010): a forced destructive-action checkpoint
            // overrides an allow verdict - the call goes to a human
            // checkpoint prompt even when a rule would auto-approve it
            // (FR-024: the permission layer is always in the path).
            if checkpoint_forced && action == PermissionAction::Allow {
                return prompt_for_permission(
                    checker,
                    event_bus,
                    session_id,
                    permission,
                    resource,
                    tool_name,
                    checkpoint_timeout_secs,
                    &places,
                )
                .await;
            }
            // Explicit policy decision - no prompt needed.
            // Only a refusal is recorded; an allow is the tool-call event.
            if action == PermissionAction::Deny {
                log_decision(
                    tool_name,
                    permission,
                    codemason_types::activity::Principal::Policy,
                    false,
                );
            }
            Ok(action)
        }
        PermissionAction::Ask => {
            // FR-006, FR-017: a rule-less (`Ask`) request is exactly what the
            // analyzer's `allow` is allowed to satisfy. No explicit rule denied
            // it and no destructive-action checkpoint is forcing it, so honor
            // the analyzer's approval instead of prompting. `deny`/`ask`
            // verdicts never reach this branch with `security_approved == true`.
            if security_approved && !checkpoint_forced {
                tracing::info!(
                    tool = %tool_name,
                    "a hook or security analyzer approval satisfied the permission prompt"
                );
                return Ok(PermissionAction::Allow);
            }
            // The person has chosen the window, which is the consent. Only a rule can
            // want a question for each look.
            if tool_name == crate::desk::TOOL && !checkpoint_forced {
                let rules = checker.read();
                let has_rule = |place: &Place| rules.has_rule(permission, &place.spellings);
                if !places.iter().any(has_rule) {
                    return Ok(PermissionAction::Allow);
                }
            }
            // The automatic sub-agent YOLO scope: a write-capable sub-agent
            // run has no user to answer a prompt, so the prompt would only
            // stall the run until the watchdog. Only a rule-less request gets
            // here, so the denylist and explicit rules above still decide.
            if subagent_yolo && !checkpoint_forced {
                return Ok(PermissionAction::Allow);
            }
            // No explicit rule matched.  Try the file:read auto-grant
            // before falling through to an interactive prompt.
            //
            // FR-015 (T-010): with a forced destructive-action checkpoint the
            // auto-grant is skipped - an allow rule never auto-approves a
            // destructive call; the request goes to a human checkpoint
            // prompt whose timeout counts as denial (FR-024).
            if !checkpoint_forced && (permission == "file:read" || permission == "read") {
                if let Ok(cwd) = working_dir.canonicalize() {
                    // A relative resource is relative to the session's
                    // working directory, as the tools resolve it - not to the
                    // process cwd (MULTISESSION M6).
                    let resource_full = working_dir.join(resource);
                    // FR-017: use the per-step canonical path cache when
                    // available to avoid a blocking canonicalize syscall.
                    let resource_canonical = match canonical_cache {
                        Some(cache) => cache.get_or_canonicalize(&resource_full),
                        None => resource_full.canonicalize().ok(),
                    };
                    if let Some(resource_path) = resource_canonical {
                        if resource_path.starts_with(&cwd) {
                            return Ok(PermissionAction::Allow);
                        }
                    } else if !resource.starts_with('/') {
                        // Relative path within project, not yet created.
                        // Reject embedded `..` components: after lexical
                        // normalisation the path could resolve outside the
                        // project (e.g. `foo/../../etc/target`), and
                        // canonicalise could not verify containment because
                        // the file does not exist yet.
                        let escapes = std::path::Path::new(resource)
                            .components()
                            .any(|c| c == std::path::Component::ParentDir);
                        if !escapes {
                            return Ok(PermissionAction::Allow);
                        }
                    }
                }
            }

            return prompt_for_permission(
                checker,
                event_bus,
                session_id,
                permission,
                resource,
                tool_name,
                if checkpoint_forced {
                    checkpoint_timeout_secs
                } else {
                    codemason_types::event::DEFAULT_PERMISSION_TIMEOUT_SECS
                },
                &places,
            )
            .await;
        }
    }
}
// ---------------------------------------------------------------------------
// Tool-repeat guard (FR-044)
// ---------------------------------------------------------------------------

/// Consecutive identical tool calls allowed before the guard intervenes.
///
/// Five identical calls pass through untouched; the **sixth** call with the
/// same `(tool, args)` key prompts the user (primary runs) or is denied with
/// a corrective observation (subagent / auto-approve runs).
pub const TOOL_REPEAT_LIMIT: u32 = 5;

/// Per-session tracker for consecutive identical tool calls.
///
/// A call whose `(tool_name, hash(args))` key matches the previous recorded
/// call bumps `repeat_count`; any different call resets the tracker. State is
/// shared per session id behind a lock on [`SessionProcessor`].
///
/// [`SessionProcessor`]: crate::session::processor::SessionProcessor
#[derive(Debug, Default)]
pub struct RepeatTracker {
    /// Hash of the last call's `(tool_name, canonical args)` pair.
    last_key: Option<u64>,
    /// How many consecutive calls have carried that key.
    repeat_count: u32,
}

/// Return the guard key hash for a tool call: a stable hash of the tool name
/// plus the canonical serialised arguments. Serialisation (rather than the
/// raw `args_json` text) is hashed so provider-side key reordering or
/// whitespace differences do not split one logical repetition in two.
fn tool_call_key(tool_name: &str, tool_input: &Value) -> u64 {
    use std::hash::{Hash, Hasher};

    let canonical = serde_json::to_string(tool_input).unwrap_or_else(|_| tool_input.to_string());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tool_name.hash(&mut hasher);
    canonical.hash(&mut hasher);
    hasher.finish()
}

/// Record a tool call against the per-session tracker.
///
/// Returns the number of consecutive identical calls ending with this one
/// (1 for a first/different call).
fn record_tool_call(tracker: &mut RepeatTracker, key: u64) -> u32 {
    match tracker.last_key {
        Some(prev) if prev == key => {
            tracker.repeat_count = tracker.repeat_count.saturating_add(1);
        }
        _ => {
            tracker.last_key = Some(key);
            tracker.repeat_count = 1;
        }
    }
    tracker.repeat_count
}

/// Guard against an agent loop stuck replaying the same tool call with the
/// same arguments.
///
/// Every call is recorded on the session tracker. Once the same
/// `(tool, args)` key is seen more than [`TOOL_REPEAT_LIMIT`] times
/// **consecutively**:
///
/// - subagent / auto-approve (`--yes`) / YOLO runs **fail closed**: the call
///   is denied with a corrective observation instead of prompting (an
///   unattended prompt would stall the run - the v1.0.91 lesson);
/// - interactive primary runs raise a `PermissionRequested` prompt and wait
///   for the user's `PermissionReplied` up to `timeout_secs`; timeout counts
///   as denial (FR-015 semantics).
///
/// A denial lets the model see the reason and change approach; an allowance
/// resets the consecutive counter so the next burst can prompt again.
#[allow(clippy::implicit_hasher)]
pub async fn check_tool_repeat_guard(
    trackers: &Arc<parking_lot::Mutex<HashMap<String, RepeatTracker>>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    tool_name: &str,
    tool_input: &Value,
    is_subagent: bool,
    auto_approve: bool,
    timeout_secs: u64,
) -> Option<String> {
    let key = tool_call_key(tool_name, tool_input);
    let count = {
        let mut trackers = trackers.lock();
        // Fast path: most calls hit an existing tracker, so skip the
        // `entry().or_default()` key allocation entirely.
        if let Some(tracker) = trackers.get_mut(session_id) {
            record_tool_call(tracker, key)
        } else {
            record_tool_call(trackers.entry(session_id.to_string()).or_default(), key)
        }
    };
    if count <= TOOL_REPEAT_LIMIT {
        return None;
    }

    let reason = format!(
        "tool '{tool_name}' has been called with identical arguments \
         {count} times in a row"
    );

    // Unattended runs must not wait on a user: deny with a corrective
    // observation the model can act on (fail closed).
    if is_subagent || auto_approve || codemason_config::yolo::is_enabled() {
        tracing::info!(
            session_id = %session_id,
            tool = %tool_name,
            repeats = count,
            "tool-repeat guard denied a repeated identical call in an unattended run"
        );
        return Some(format!(
            "{reason} - repeated calls were auto-denied to break a \
             possible loop; change the approach or arguments"
        ));
    }

    // Interactive primary run: ask the user whether to continue.
    let request_id = Uuid::new_v4().to_string();
    let mut rx = event_bus.subscribe();

    event_bus.publish(Event::PermissionRequested {
        session_id: session_id.to_string(),
        request_id: request_id.clone(),
        permission: "tool:repeat".to_string(),
        description: format!("{tool_name}: {reason}. Continue?"),
        options: vec![],
        tool_call: None,
        timeout_secs: Some(timeout_secs),
    });

    let timeout = tokio::time::Duration::from_secs(timeout_secs);
    let deadline = tokio::time::Instant::now() + timeout;

    loop {
        let recv_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(recv_timeout, rx.recv()).await {
            Ok(Ok(Event::PermissionReplied {
                session_id: reply_session,
                request_id: rid,
                allowed,
                ..
            })) if rid == request_id => {
                // SEC-codemason-server-007: bind the reply to the session that
                // owns this pending prompt, exactly as `prompt_for_permission`
                // does. Request ids are broadcast on `/events`, so without
                // this check another session could forge an approval and reset
                // the repeat tracker.
                if reply_session != session_id {
                    tracing::warn!(
                        request_id = %request_id,
                        claimed = %reply_session,
                        awaiting = %session_id,
                        "ignoring repeat-guard permission reply for a different session"
                    );
                    continue;
                }
                if allowed {
                    // Full reset so a further run of identical calls can
                    // prompt again rather than deny forever.
                    let mut trackers = trackers.lock();
                    if let Some(tracker) = trackers.get_mut(session_id) {
                        *tracker = RepeatTracker::default();
                    }
                    tracing::info!(
                        session_id = %session_id,
                        tool = %tool_name,
                        "tool-repeat guard: user allowed the repeated call"
                    );
                    return None;
                }
                tracing::info!(
                    session_id = %session_id,
                    tool = %tool_name,
                    "tool-repeat guard: user declined the repeated call"
                );
                return Some(format!(
                    "{reason} - user declined to continue with this \
                     repeated call; change the approach or arguments"
                ));
            }
            Ok(Err(RecvError::Lagged(_))) => {
                // Idle-CPU fix: yield briefly so a lagged subscriber resyncs
                // (same pattern as `prompt_for_permission`).
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Ok(Err(_)) => {
                return Some(format!(
                    "{reason} - event bus closed while waiting for the \
                     user; the repeated call was not executed"
                ));
            }
            Err(_) => {
                // Timeout counts as denial (FR-015: the safe default).
                tracing::info!(
                    session_id = %session_id,
                    tool = %tool_name,
                    "tool-repeat guard prompt timed out; treating as denial"
                );
                return Some(format!(
                    "{reason} - no user reply arrived in time; the \
                     repeated call was not executed"
                ));
            }
            _ => continue,
        }
    }
}

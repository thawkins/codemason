//! Loop state for goal-driven agentic runs.
//!
//! This module carries the specification of a goal-driven loop run
//! ([`LoopSpec`]) and the runtime tracker that enforces the loop's stop
//! conditions ([`LoopTracker`]). It formalises the loop contract described in
//! `specs/agentloop/SPEC.md` (FR-006, FR-013, FR-014): a loop is started with
//! a structured goal - an agent, a goal text, an optional verification
//! command, scope boundaries, read-only constraints, a tool set, and budget
//! limits - and iterates plan-act-observe until a stop condition fires.
//!
//! # Usage (`/loop`)
//!
//! ```text
//! /loop                              # interactive setup dialog
//! /loop <agent> <goal text...>       # start immediately with documented defaults
//! ```
//!
//! # Goal format
//!
//! | Field | Meaning |
//! | ----- | ------- |
//! | Success state | what must be true for the loop to complete |
//! | Verification command | runs when the model responds without tool calls; gates completion (FR-007) |
//! | Scope boundaries | path globs file operations must stay inside |
//! | Constraints | read-only path globs; writes denied as observations (FR-021) |
//! | Tool set | restricted tool surface; out-of-set calls denied (FR-008, FR-009) |
//! | Budget | max iterations (`max_steps`) and accumulated tokens (`cost_limit`) |
//!
//! # Stop conditions ([`StopCondition`])
//!
//! - `GoalAchieved`       - the model signalled completion (verification passed).
//! - `UnrecoverableError` - a stage failed unrecoverably; no retry.
//! - `BudgetExhausted`    - the step or token budget was consumed.
//! - `HumanIntervention`  - the user interrupted or denied a checkpoint.
//!
//! Dependencies: `serde` (serialisable loop specs), `globset` (already a
//! dependency of this crate for permission-rule matching; no new
//! dependencies are introduced).

use std::path::{Component, Path, PathBuf};

use globset::{Glob, GlobMatcher};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A goal-driven agentic loop specification.
///
/// Captured when a loop is started with the `/loop` command, stored with it until it
/// is over, and consulted at every iteration. The fields mirror the
/// structured goal format of the specification: success state
/// ([`LoopSpec::goal`] plus the optional [`LoopSpec::verify_cmd`]), scope
/// boundaries ([`LoopSpec::scope`]), constraints
/// ([`LoopSpec::read_only`]), the restricted tool surface
/// ([`LoopSpec::tool_set`]), and the budget knobs
/// ([`LoopSpec::max_steps`], [`LoopSpec::cost_limit`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopSpec {
    /// The agent preset driving the loop (e.g. `coder`, `general`).
    pub agent: String,
    /// The goal text: the success state the loop must reach.
    pub goal: String,
    /// Optional verification command whose exit status gates goal
    /// achievement (FR-007). `None` means a no-tool-call response completes
    /// the loop directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_cmd: Option<String>,
    /// Scope boundaries as glob patterns (FR-022). File operations outside
    /// these patterns are out of scope. An empty list means the working
    /// directory (no extra restriction).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    /// Read-only constraints as glob patterns (FR-021). Writes to matching
    /// paths are denied so the agent cannot satisfy the goal by modifying
    /// protected files such as tests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only: Vec<String>,
    /// Restricted tool surface (FR-008). An empty list means all tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_set: Vec<String>,
    /// Step budget: maximum number of iterations (FR-013). `None` means the
    /// agent/config default applies.
    pub max_steps: Option<u32>,
    /// Cost budget: maximum accumulated tokens across the run (FR-014).
    /// `None` means no token-cost gate.
    pub cost_limit: Option<u64>,
    /// Whether destructive-action checkpoints are forced (FR-015).
    pub checkpoints: bool,
    /// Checkpoint-prompt timeout override in seconds (FR-015). `None` means
    /// the `loop.checkpoint_timeout_secs` config default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_timeout_secs: Option<u32>,
    /// Whether a goal check decides that the goal is met, for a loop without a
    /// verification command. `None` means the `loop.judge` config default
    /// applies, or that the loop is older than the check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<bool>,
}

impl LoopSpec {
    /// Create a minimal spec: the named agent pursuing `goal` with default
    /// budgets and checkpoints on.
    pub fn new(agent: impl Into<String>, goal: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            goal: goal.into(),
            verify_cmd: None,
            scope: Vec::new(),
            read_only: Vec::new(),
            tool_set: Vec::new(),
            max_steps: None,
            cost_limit: None,
            checkpoints: true,
            checkpoint_timeout_secs: None,
            judge: None,
        }
    }

    /// Whether the spec restricts file access beyond the working directory.
    pub fn has_scope(&self) -> bool {
        !self.scope.is_empty()
    }

    /// Whether the spec restricts the tool surface.
    pub fn has_tool_set(&self) -> bool {
        !self.tool_set.is_empty()
    }
}

impl Default for LoopSpec {
    fn default() -> Self {
        Self::new("general", String::new())
    }
}

/// Why a loop run terminated.
///
/// One variant per specification stop condition; the string form is the
/// termination status published on the event bus (FR-010 - FR-013 of the
/// spec's status model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StopCondition {
    /// The model signalled completion and any verification command passed.
    GoalAchieved,
    /// A loop stage failed unrecoverably; the run stopped without retrying.
    UnrecoverableError,
    /// The step budget or token cost budget was exhausted.
    BudgetExhausted,
    /// The user interrupted the run or denied a forced checkpoint.
    HumanIntervention,
}

impl StopCondition {
    /// Stable serialisable label for this stop condition (`completed`,
    /// `error`, `budget_exhausted`, `interrupted`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GoalAchieved => "completed",
            Self::UnrecoverableError => "error",
            Self::BudgetExhausted => "budget_exhausted",
            Self::HumanIntervention => "interrupted",
        }
    }

    /// Whether this stop condition counts as a successful run.
    pub fn is_success(self) -> bool {
        matches!(self, Self::GoalAchieved)
    }
}

/// Runtime tracker for one loop run: enforces the budget gates
/// (FR-013, FR-014) and carries the loop's terminal stop condition.
///
/// The tracker is the single source of truth for "has the loop stopped?" -
/// once [`LoopTracker::stop`] is set, no further stage may run (FR-017:
/// no iteration after a stop condition).
///
/// PERF-035: every field is `Copy`, so `LoopTracker` is `Copy` and the per-loop-
/// step `active_loops.get(...).cloned()` / `persist_loop_tracker` round-trips are
/// bitwise copies rather than heap clones.
#[derive(Debug, Clone, Copy)]
pub struct LoopTracker {
    /// Number of completed iterations.
    steps: u32,
    /// Accumulated token usage (input + output) across the run.
    tokens: u64,
    /// Consecutive recoverable-failure counter (FR-012 of the spec's error
    /// model); reset on every successful observation.
    consecutive_failures: u32,
    /// Goal checks that found the goal not met.
    goal_checks: u32,
    /// Set when a stop condition fired; no stage may run afterwards.
    stopped: Option<StopCondition>,
    /// The budget limits this tracker enforces.
    max_steps: Option<u32>,
    cost_limit: Option<u64>,
}

impl LoopTracker {
    /// Create a tracker for a run bounded by `spec`'s budgets.
    pub fn new(spec: &LoopSpec) -> Self {
        Self::with_budgets(spec.max_steps, spec.cost_limit)
    }

    /// Create a tracker for a loop that goes on after `steps` steps and `tokens`
    /// tokens. Its count of goal checks starts again.
    pub fn resumed(spec: &LoopSpec, steps: u32, tokens: u64) -> Self {
        Self {
            steps,
            tokens,
            ..Self::new(spec)
        }
    }

    /// Create a tracker with explicit budgets (test helper).
    pub fn with_budgets(max_steps: Option<u32>, cost_limit: Option<u64>) -> Self {
        Self {
            steps: 0,
            tokens: 0,
            consecutive_failures: 0,
            goal_checks: 0,
            stopped: None,
            max_steps,
            cost_limit,
        }
    }

    /// The number of completed iterations.
    pub fn steps(&self) -> u32 {
        self.steps
    }

    /// The accumulated token usage.
    pub fn tokens(&self) -> u64 {
        self.tokens
    }

    /// The consecutive recoverable-failure counter.
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// The configured step budget (`None` = unbounded).
    ///
    /// Read access for the loop's budget-exhaustion reason message
    /// (spec `agentloop` T-008 / FR-013).
    pub fn max_steps(&self) -> Option<u32> {
        self.max_steps
    }

    /// The configured token cost budget (`None` = no gate).
    ///
    /// Read access for the loop's budget-exhaustion reason message
    /// (spec `agentloop` T-008 / FR-014).
    pub fn cost_limit(&self) -> Option<u64> {
        self.cost_limit
    }

    /// The stop condition if the loop has terminated, else `None`.
    pub fn stop_condition(&self) -> Option<StopCondition> {
        self.stopped
    }

    /// Whether the loop has terminated (no stage may run afterwards).
    pub fn is_stopped(&self) -> bool {
        self.stopped.is_some()
    }

    /// Budget gate (FR-013, FR-014): evaluated BEFORE sending an LLM
    /// request. Returns the breaching stop condition when the step count has
    /// reached `max_steps` or the token tally has reached `cost_limit`.
    pub fn budget_breach(&self) -> Option<StopCondition> {
        if let Some(max) = self.max_steps {
            if self.steps >= max {
                return Some(StopCondition::BudgetExhausted);
            }
        }
        if let Some(limit) = self.cost_limit {
            if self.tokens >= limit {
                return Some(StopCondition::BudgetExhausted);
            }
        }
        None
    }

    /// Record the start of an iteration: increments the step counter.
    ///
    /// Returns `false` (and records nothing) when the loop is already
    /// stopped or the budget would be breached by starting another step.
    pub fn begin_step(&mut self) -> bool {
        if self.is_stopped() || self.budget_breach().is_some() {
            return false;
        }
        self.steps += 1;
        true
    }

    /// Record token usage observed for the last LLM exchange (FR-014):
    /// adds `input_tokens + output_tokens` to the tally.
    pub fn record_tokens(&mut self, input_tokens: u64, output_tokens: u64) {
        self.tokens = self
            .tokens
            .saturating_add(input_tokens.saturating_add(output_tokens));
    }

    /// Record a successful observation: resets the consecutive-failure
    /// counter.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
    }

    /// Record a recoverable failure; returns `true` when the consecutive
    /// count now exceeds the retry allowance (3), signalling the loop should
    /// stop with [`StopCondition::UnrecoverableError`].
    pub fn record_failure(&mut self) -> bool {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.consecutive_failures > 3
    }

    /// How many goal checks found the goal not met.
    pub fn goal_checks(&self) -> u32 {
        self.goal_checks
    }

    /// Record a goal check that found the goal not met.
    ///
    /// # Returns
    ///
    /// How many there are now.
    pub fn record_goal_check(&mut self) -> u32 {
        self.goal_checks = self.goal_checks.saturating_add(1);
        self.goal_checks
    }

    /// Stop the loop with `condition`. Idempotent: the first condition wins;
    /// later calls are ignored (FR-017). Returns the effective condition.
    pub fn stop(&mut self, condition: StopCondition) -> StopCondition {
        if let Some(existing) = self.stopped {
            return existing;
        }
        self.stopped = Some(condition);
        condition
    }
}

/// Compile a glob pattern list into matchers; invalid patterns are skipped
/// (they cannot match anything). Invalid patterns are logged so a silently
/// emptied restriction set is diagnosable.
fn compile_globs(patterns: &[String], kind: &str) -> Vec<GlobMatcher> {
    patterns
        .iter()
        .filter_map(|p| match Glob::new(p) {
            Ok(g) => Some(g.compile_matcher()),
            Err(e) => {
                tracing::warn!(
                    pattern = %p,
                    kind,
                    error = %e,
                    "invalid glob pattern in loop restriction; it will not match anything",
                );
                None
            }
        })
        .collect()
}

/// Restriction checks for a [`LoopSpec`] against concrete tool invocations.
///
/// These helpers are the shared predicates the permission layer will consult
/// in later tasks (T-009): tool-set restriction (FR-008/FR-009), scope
/// boundaries (FR-022), and read-only constraints (FR-021).
impl LoopSpec {
    /// Whether `tool_name` is allowed under this spec's tool set
    /// (FR-008). `true` when no tool set is configured or the set names the
    /// `any` pseudo entry (FR-029).
    pub fn allows_tool(&self, tool_name: &str) -> bool {
        !self.has_tool_set()
            || self.tool_set.iter().any(|entry| {
                crate::tool::allowed_tools::is_any_tool_entry(entry) || entry == tool_name
            })
    }

    /// The read-only-constraint denial message for `path` (FR-021). Shared by
    /// the bash and write-tool branches of [`LoopSpec::deny_reason`].
    fn read_only_violation(&self, path: &str) -> String {
        format!(
            "constraint violation: path '{path}' is read-only for this loop \
             (read-only constraints: {}). The goal must be satisfied without \
             modifying protected paths.",
            self.read_only.join(", ")
        )
    }

    /// The violation message for `path` outside the working directory, the
    /// scope of a loop that configures none (FR-022).
    fn working_dir_violation(path: &str, working_dir: &Path) -> String {
        format!(
            "scope violation: path '{path}' is outside the loop's working \
             directory ({}). Without configured scope boundaries a loop works \
             inside its working directory only.",
            working_dir.display()
        )
    }

    /// The scope-boundary violation message for `path` (FR-022).
    fn scope_violation(&self, path: &str) -> String {
        format!(
            "scope violation: path '{path}' is outside the loop's scope \
             boundaries ({}). Restrict file operations to the configured scope.",
            self.scope.join(", ")
        )
    }
}
/// Tools that mutate the workspace or protected state (FR-021).
///
/// Includes canonical tool names and their legacy aliases. `Bash` is
/// special-cased: its sub-commands are scanned for write-ish commands instead
/// of matching the tool name.
pub const LOOP_WRITE_TOOLS: &[&str] = &[
    "Write",
    "create",
    "Edit",
    "multi_edit",
    "multiedit",
    "patch",
    "apply_patch",
    "append_to_file",
    "update_file",
    "write_file",
    "rm",
    "move_file",
    "copy_file",
    "make_directory",
    "memory_store",
    "memory_forget",
    "memory_replace",
    "memory_write",
    "pdf_write",
];

/// Bash-class tools: the shell tool and every registered alias of it.
///
/// A class predicate, not a command inspection: a policy that gates shell access
/// (spec `teamssetup` FR-014 gates an unapproved teammate's write- and
/// bash-class calls) refuses the *tool*, because deciding whether a particular
/// command string mutates the workspace is a heuristic
/// (`bash_sub_command_is_write`) and a gate built on a heuristic is a gate with
/// holes. Name matching follows [`LOOP_WRITE_TOOLS`]: canonical name plus the
/// registered aliases.
pub const LOOP_BASH_TOOLS: &[&str] = &["Bash", "run_code"];

/// Bash commands treated as filesystem writes for read-only-constraint
/// checks (best-effort, matching the permission layer's best-effort bash
/// splitting). `sed` is handled separately (in-place flag); `git` and
/// package managers are left to the checkpoint layer.
const BASH_WRITE_COMMANDS: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "ln", "mkdir", "touch", "truncate", "shred", "dd", "tee", "chmod",
    "chown", "chattr", "install",
];

/// Mandatory safety tools that stay available even when a loop tool set is
/// configured (FR-008): control/introspection plus the memory tools.
pub const LOOP_ALWAYS_ALLOWED_TOOLS: &[&str] = &[
    "think",
    "AskUserQuestion",
    "agent_complete",
    "model_info",
    "memory_store",
    "memory_recall",
    "memory_forget",
    "conversation_search",
    "session_search",
];

/// Parameter names that carry a filesystem path in tool input JSON.
const PATH_PARAM_NAMES: &[&str] = &[
    "path",
    "file_path",
    "source",
    "destination",
    "target",
    "dir",
    "directory",
    "paths",
    "file",
];

/// A tool-call path resolved against the loop's working directory.
///
/// `.` is dropped and `..` removes the component before it (so a path that
/// does not exist yet resolves too), and symlinks in the existing prefix are
/// resolved: a workspace link `src/helper -> ../tests/golden.rs` must meet the
/// `tests/**` read-only glob, not the spelling `src/helper`.
struct ResolvedPath {
    /// The path as the tool call spelled it, for the denial message.
    raw: String,
    /// The path relative to the working directory, `/`-separated (`.` for the
    /// directory itself); `None` when it lies outside the working directory.
    relative: Option<String>,
    /// The resolved absolute path.
    absolute: String,
}

impl ResolvedPath {
    /// Resolve `raw` against `working_dir`. A `~` path names the home
    /// directory, which is outside the working directory.
    fn new(raw: &str, working_dir: &Path) -> Self {
        if raw.starts_with('~') {
            return Self {
                raw: raw.to_string(),
                relative: None,
                absolute: raw.to_string(),
            };
        }
        let base = resolve_existing_symlinks(&lexical_normalize(working_dir));
        let absolute = resolve_existing_symlinks(&lexical_normalize(&base.join(raw)));
        let relative = absolute.strip_prefix(&base).ok().map(|rel| {
            let parts: Vec<_> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect();
            if parts.is_empty() {
                ".".to_string()
            } else if raw.ends_with('/') {
                // Keep a directory's trailing slash: `src/` must still meet
                // `src/**` as it did before resolution.
                format!("{}/", parts.join("/"))
            } else {
                parts.join("/")
            }
        });
        Self {
            raw: raw.to_string(),
            relative,
            absolute: absolute.to_string_lossy().into_owned(),
        }
    }

    /// Whether any matcher matches the relative form (the usual project
    /// glob such as `tests/**`) or the absolute form (a glob such as
    /// `/etc/**`).
    fn matches_any(&self, matchers: &[GlobMatcher]) -> bool {
        matchers.iter().any(|m| {
            self.relative.as_deref().is_some_and(|rel| m.is_match(rel))
                || m.is_match(&self.absolute)
        })
    }
}

/// Remove `.` and resolve `..` without touching the filesystem. A `..` at the
/// root stays at the root.
pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                out.push(component.as_os_str());
            }
        }
    }
    out
}

/// Resolve symlinks in the longest existing prefix of `path`, then append the
/// components that do not exist yet unchanged. A path that does not exist
/// (or cannot be canonicalised) keeps its lexical form, so the check still
/// works for files a tool is about to create.
fn resolve_existing_symlinks(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path.to_path_buf();
    while let Some(name) = cursor.file_name().map(|n| n.to_os_string()) {
        suffix.push(name);
        if !cursor.pop() {
            break;
        }
        if let Ok(mut canonical) = cursor.canonicalize() {
            for component in suffix.iter().rev() {
                canonical.push(component);
            }
            return canonical;
        }
    }
    path.to_path_buf()
}

/// Extract candidate filesystem paths from tool input JSON for scope /
/// read-only checks, and for the drift watcher's description of a call.
///
/// Top-level path-named parameters (`path`, `file_path`, `source`, ...) and
/// every object nested under an `edits`-style array contribute their
/// path-named values, so `multi_edit`-style batch inputs are checked too.
/// `patch` and `apply_patch` name their targets inside the patch payload, so
/// they contribute the file lists from the tools' own parsers: a write target
/// that exists only in the diff text must not be invisible to the loop's
/// read-only and scope checks.
pub(crate) fn candidate_paths(tool_name: &str, input: &Value) -> Vec<String> {
    let mut found = Vec::new();
    match tool_name {
        "apply_patch" => {
            found.extend(codemason_tools_core::apply_patch::permission_paths(input));
        }
        "patch" => {
            found.extend(codemason_tools_core::patch::permission_paths(input));
        }
        _ => {}
    }
    let collect_value = |value: &Value, out: &mut Vec<String>| match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => {
            for item in items {
                if let Value::String(s) = item {
                    out.push(s.clone());
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {}
    };
    for name in PATH_PARAM_NAMES {
        if let Some(value) = input.get(*name) {
            collect_value(value, &mut found);
        }
    }
    // Batch-edit inputs: collect path-named parameters from each edit object
    // (e.g. `multi_edit` / `multiedit` `{"edits": [{"file_path": ...}]}`).
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        for edit in edits {
            if let Value::Object(map) = edit {
                for name in PATH_PARAM_NAMES {
                    if let Some(value) = map.get(*name) {
                        collect_value(value, &mut found);
                    }
                }
            }
        }
    }
    found
}

/// One simple command of a bash command string, split into argument words and
/// redirection targets by [`parse_bash_command`].
#[derive(Debug, Default)]
struct BashSimpleCommand {
    /// Argument words (command name first) with quotes and escapes removed.
    words: Vec<String>,
    /// Redirection targets; `true` marks an output (write) redirection.
    redirects: Vec<(String, bool)>,
}

/// Characters that end an unquoted shell word.
fn is_shell_metachar(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')')
}

/// Reserved words that may precede a simple command (`then rm x`, `! rm x`,
/// `{ rm x; }`). They are dropped from the front of a command so the command
/// that actually runs is the one checked.
const BASH_RESERVED_WORDS: &[&str] = &[
    "!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "time",
];

/// Read the body of a `(...)` group whose opening `(` ends just before `*i`,
/// leaving `*i` after the matching `)`. Quotes and escapes are skipped so a
/// quoted `)` does not close the group. An unclosed group runs to the end.
fn read_balanced_parens(chars: &[char], i: &mut usize) -> String {
    let start = *i;
    let mut depth = 1usize;
    while let Some(&c) = chars.get(*i) {
        *i += 1;
        match c {
            '\\' => *i += 1,
            '\'' => {
                while chars.get(*i).is_some_and(|q| *q != '\'') {
                    *i += 1;
                }
                *i += 1;
            }
            '"' => {
                while let Some(&q) = chars.get(*i) {
                    *i += if q == '\\' { 2 } else { 1 };
                    if q == '"' {
                        break;
                    }
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return chars[start..*i - 1].iter().collect();
                }
            }
            _ => {}
        }
    }
    chars
        .get(start..)
        .map(|rest| rest.iter().collect())
        .unwrap_or_default()
}

/// Read the body of a backtick substitution whose opening backtick ends just
/// before `*i`, leaving `*i` after the closing backtick.
fn read_backticks(chars: &[char], i: &mut usize) -> String {
    let mut body = String::new();
    while let Some(&c) = chars.get(*i) {
        *i += 1;
        match c {
            '`' => break,
            '\\' => {
                body.extend(chars.get(*i));
                *i += 1;
            }
            _ => body.push(c),
        }
    }
    body
}

/// Read one shell word starting at `*i`, removing quotes and backslash
/// escapes so a quoted or escaped `>`, `<`, `;` or space stays part of the
/// filename. Returns the word and whether any part of it was quoted or
/// escaped (a quoted `2` before `>` is an argument, not a file descriptor).
/// The body of each `$(...)` or backtick substitution (unquoted or inside
/// double quotes) is pushed to `subs` and left out of the word: the shell runs
/// it as a command of its own.
fn read_shell_word(chars: &[char], i: &mut usize, subs: &mut Vec<String>) -> (String, bool) {
    let mut word = String::new();
    let mut quoted = false;
    while let Some(&c) = chars.get(*i) {
        match c {
            '\'' => {
                quoted = true;
                *i += 1;
                while let Some(&q) = chars.get(*i) {
                    *i += 1;
                    if q == '\'' {
                        break;
                    }
                    word.push(q);
                }
            }
            '"' => {
                quoted = true;
                *i += 1;
                while let Some(&q) = chars.get(*i) {
                    *i += 1;
                    match q {
                        '"' => break,
                        '$' if chars.get(*i) == Some(&'(') => {
                            *i += 1;
                            subs.push(read_balanced_parens(chars, i));
                        }
                        '`' => subs.push(read_backticks(chars, i)),
                        // Inside double quotes a backslash escapes only these.
                        '\\' if matches!(chars.get(*i), Some('"' | '\\' | '$' | '`')) => {
                            word.extend(chars.get(*i));
                            *i += 1;
                        }
                        _ => word.push(q),
                    }
                }
            }
            '\\' => {
                quoted = true;
                word.extend(chars.get(*i + 1));
                *i += 2;
            }
            '$' if chars.get(*i + 1) == Some(&'(') => {
                *i += 2;
                subs.push(read_balanced_parens(chars, i));
            }
            '`' => {
                *i += 1;
                subs.push(read_backticks(chars, i));
            }
            _ if is_shell_metachar(c) => break,
            _ => {
                word.push(c);
                *i += 1;
            }
        }
    }
    (word, quoted)
}

/// Split a bash command string into simple commands (on unquoted `;`, `&`,
/// `|`, `&&`, `||`, newline), each with its argument words and redirection
/// targets kept apart.
///
/// Best-effort shell tokenizer: quoting and backslash escapes are honoured so
/// a filename such as `'a>b'` is one argument, and a redirection glued to an
/// argument (`key>/dev/null`) ends that argument rather than swallowing it.
/// Redirections handled: `>`, `>>`, `>|`, `<`, `<>`, `&>`, `&>>`, an optional
/// numeric fd prefix (`2>`), and duplications (`2>&1`, `<&0`, `>&-`), which
/// name no file. Here-doc / here-string words (`<<`, `<<<`) are not files.
///
/// Nested commands are returned as simple commands of their own: command
/// substitution (`$(...)`, backticks, also inside double quotes), process
/// substitution (`<(...)`, `>(...)`) and subshell / group bodies (`(...)`,
/// `{ ...; }`), with a leading reserved word (`then`, `do`, `!`) dropped.
/// Variable and other expansions are not interpreted.
fn parse_bash_command(command: &str) -> Vec<BashSimpleCommand> {
    let chars: Vec<char> = command.chars().collect();
    let mut commands = Vec::new();
    let mut current = BashSimpleCommand::default();
    let mut subs = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c.is_whitespace() && c != '\n' {
            i += 1;
            continue;
        }
        let at = |offset: usize| chars.get(i + offset).copied();
        let op_len = match (c, at(1), at(2)) {
            ('<' | '>', Some('('), _) => {
                i += 2;
                subs.push(read_balanced_parens(&chars, &mut i));
                continue;
            }
            ('&', Some('>'), Some('>')) => 3,
            ('&', Some('>'), _) => 2,
            ('>' | '<', Some('&'), _) => 2,
            ('>', Some('>' | '|'), _) => 2,
            ('>', _, _) => 1,
            ('<', Some('<'), Some('<')) => 3,
            ('<', Some('<' | '>'), _) => 2,
            ('<', _, _) => 1,
            ('\n' | ';' | '|' | '&' | '(' | ')', _, _) => {
                commands.push(std::mem::take(&mut current));
                i += 1;
                continue;
            }
            _ => 0,
        };
        if op_len == 0 {
            let (word, quoted) = read_shell_word(&chars, &mut i, &mut subs);
            if !quoted && current.words.is_empty() && BASH_RESERVED_WORDS.contains(&word.as_str()) {
                continue;
            }
            // An unquoted all-digit word glued to `>`/`<` is a file
            // descriptor (`2>`), not an argument.
            let is_fd = !quoted
                && !word.is_empty()
                && word.chars().all(|d| d.is_ascii_digit())
                && matches!(chars.get(i), Some('>' | '<'));
            if !is_fd {
                current.words.push(word);
            }
            continue;
        }
        let here_doc = c == '<' && at(1) == Some('<');
        let write = c != '<' || at(1) == Some('>');
        // `>&` / `<&`: a duplication unless the word names a file (`>&file`).
        let dup = c != '&' && at(1) == Some('&');
        i += op_len;
        while chars
            .get(i)
            .is_some_and(|w| w.is_whitespace() && *w != '\n')
        {
            i += 1;
        }
        let (target, _) = read_shell_word(&chars, &mut i, &mut subs);
        let is_fd_dup = dup && (target == "-" || target.chars().all(|d| d.is_ascii_digit()));
        if !target.is_empty() && !here_doc && !is_fd_dup {
            current.redirects.push((target, write));
        }
    }
    commands.push(current);
    for sub in subs {
        commands.extend(parse_bash_command(&sub));
    }
    commands.retain(|cmd| !cmd.words.is_empty() || !cmd.redirects.is_empty());
    commands
}

/// Extract path-looking tokens from a bash command string for scope /
/// read-only checks: argument words and redirection targets alike. Only
/// tokens containing a `/` (or starting with `~`) are considered paths;
/// flags (`-rf`, `--force`) and plain words are skipped.
fn bash_path_tokens(command: &str) -> Vec<String> {
    parse_bash_command(command)
        .into_iter()
        .flat_map(|cmd| {
            let redirects = cmd.redirects.into_iter().map(|(target, _)| target);
            cmd.words.into_iter().chain(redirects)
        })
        // URLs (`https://...`) are not filesystem paths, and `key=value`
        // tokens whose value side is not path-like (e.g. `--format=json`)
        // are options, not write targets. Treating either as a path produced
        // spurious scope-violation denials for ordinary commands.
        .filter(|token| !token.contains("://"))
        .filter(|token| match token.split_once('=') {
            Some((name, value)) => value.contains('/') && (name.is_empty() || !name.contains('/')),
            None => true,
        })
        .filter(|token| token.contains('/') || token.starts_with('~'))
        // Discarding output is not a file operation: `/dev/null` is outside
        // any scope glob, so keeping it denied every `2>/dev/null` command.
        .filter(|token| token != DEV_NULL)
        .collect()
}

/// The null device, exempt from scope checks (see [`bash_path_tokens`]).
const DEV_NULL: &str = "/dev/null";

/// Whether one bash simple command mutates the files named by its arguments.
///
/// Best-effort heuristic: file-mutating command names count unconditionally;
/// `sed` counts when an in-place flag (`-i`) is present. Output redirection
/// is not counted here: it writes only its target, which
/// [`bash_write_targets`] reports, never the command's arguments (so
/// `grep pat tests/a.rs > /dev/null` does not write `tests/a.rs`). Package
/// managers / build tools and `git` are NOT treated as path writes here -
/// destructive commands are the concern of the checkpoint layer (spec
/// T-010), not the read-only path constraint.
fn bash_command_writes_args(words: &[String]) -> bool {
    let Some(name) = words.first() else {
        return false;
    };
    if BASH_WRITE_COMMANDS.contains(&name.as_str()) {
        return true;
    }
    // In-place edit detection: the short bundled form (`-i`, `-ibak`), any
    // bundled short-flag cluster containing `i` after the dash, and the long
    // `--in-place` form.
    name == "sed"
        && words.iter().any(|t| {
            (t == "--in-place")
                || (t.starts_with('-') && !t.starts_with("--") && t.len() > 1 && t.contains('i'))
        })
}

/// Every path a bash simple command writes: for a file-mutating command each
/// operand (non-option argument after the name, bare filenames included, and
/// every argument after the `--` option terminator even when it starts with
/// `-`), plus every output-redirection target. All redirection targets are
/// reported, so `echo x > tests/a.rs 2>/dev/null` still yields `tests/a.rs`.
fn bash_write_targets(cmd: &BashSimpleCommand) -> Vec<String> {
    let mut targets = Vec::new();
    if bash_command_writes_args(&cmd.words) {
        let name = cmd.words.first().map(String::as_str).unwrap_or("");
        // `dd` operands are `key=value` pairs: only `of=` names a write, and
        // its value - not the literal `of=tests/a.rs` - is the path.
        let dd = name == "dd";
        // `chmod`/`chown` take a mode/owner operand first that is not a path.
        let skip_leading_operand = matches!(name, "chmod" | "chown");
        let mut first_operand = true;
        let mut options_ended = false;
        for word in cmd.words.iter().skip(1) {
            if !options_ended && word == "--" {
                options_ended = true;
                continue;
            }
            if (!options_ended && word.starts_with('-')) || word.is_empty() {
                continue;
            }
            if dd {
                if let Some(value) = word.strip_prefix("of=")
                    && !value.is_empty()
                {
                    targets.push(value.to_string());
                }
                continue;
            }
            if skip_leading_operand && first_operand {
                first_operand = false;
                continue;
            }
            first_operand = false;
            targets.push(word.clone());
        }
    }
    targets.extend(
        cmd.redirects
            .iter()
            .filter(|(_, write)| *write)
            .map(|(target, _)| target.clone()),
    );
    targets
}

impl LoopSpec {
    /// Evaluate the loop's restrictions against one tool invocation.
    ///
    /// Returns `Some(reason)` - the denial observation to append to the
    /// model's context - when the call must not execute:
    ///
    /// - **tool out of scope** (FR-009): the tool is not in the configured
    ///   tool set and is not a mandatory safety tool.
    /// - **read-only constraint** (FR-021): a write tool (or a write-ish
    ///   bash sub-command) targets a path matched by the read-only globs.
    /// - **scope violation** (FR-022): a file-operation path falls outside
    ///   the configured scope boundaries.
    ///
    /// `None` means the call may proceed to the normal permission layer.
    ///
    /// Order of checks: tool set first (cheapest, most structural), then
    /// read-only constraints, then scope boundaries.
    pub fn deny_reason(
        &self,
        tool_name: &str,
        input: &Value,
        working_dir: &Path,
    ) -> Option<String> {
        // FR-008/FR-009: outside the loop's tool set (mandatory safety tools
        // excepted). No configured tool set means every tool is allowed.
        if !self.allows_tool(tool_name) {
            let mandatory = LOOP_ALWAYS_ALLOWED_TOOLS.contains(&tool_name);
            if !mandatory {
                return Some(format!(
                    "scope violation: tool out of scope - tool '{tool_name}' is \
                     outside the loop's tool set (allowed: {}). Continue with \
                     the tools configured for this loop.",
                    self.tool_set.join(", ")
                ));
            }
        }

        // FR-021/FR-022 path checks apply to explicit path parameters, and
        // for bash to path-looking tokens in the command string. Every path is
        // resolved against the working directory first, so `./tests/a.rs`,
        // `/work/tests/a.rs` and `src/../tests/a.rs` all meet the same globs.
        let resolve = |path: &String| ResolvedPath::new(path, working_dir);
        // Shell-spawning tools: `Bash` and its aliases, plus a `bg` spawn,
        // which runs its `command` outside the loop's shell check until it is
        // classified here too.
        let shell_command: Option<&str> = if LOOP_BASH_TOOLS.contains(&tool_name) {
            Some(input.get("command").and_then(Value::as_str).unwrap_or(""))
        } else if tool_name == "bg" && input.get("action").and_then(Value::as_str) == Some("spawn")
        {
            Some(input.get("command").and_then(Value::as_str).unwrap_or(""))
        } else {
            None
        };
        let is_shell = shell_command.is_some();
        let (paths, bash_writes): (Vec<ResolvedPath>, Vec<ResolvedPath>) =
            if let Some(command) = shell_command {
                let writes = parse_bash_command(command)
                    .iter()
                    .flat_map(bash_write_targets)
                    .filter(|target| target != DEV_NULL)
                    .map(|target| resolve(&target))
                    .collect();
                let mut path_tokens = bash_path_tokens(command);
                // `bg` may spawn in another directory; that directory is part
                // of the invocation's path surface too.
                if let Some(dir) = input.get("working_dir").and_then(Value::as_str)
                    && !dir.is_empty()
                {
                    path_tokens.push(dir.to_string());
                }
                (path_tokens.iter().map(resolve).collect(), writes)
            } else {
                (
                    candidate_paths(tool_name, input)
                        .iter()
                        .map(resolve)
                        .collect(),
                    Vec::new(),
                )
            };

        // Compile each matcher list once per denial check: this function runs
        // for every tool call in a loop, and both branches below call the
        // path predicates per token, so recompiling the glob sets inside the
        // loops multiplied the same expensive work by the token count.
        let read_only_matchers =
            (!self.read_only.is_empty()).then(|| compile_globs(&self.read_only, "read_only"));
        let scope_matchers = self
            .has_scope()
            .then(|| compile_globs(&self.scope, "scope"));

        // FR-021: a write tool, or a filesystem-mutating bash sub-command,
        // whose target matches a read-only constraint is denied.
        let written: &[ResolvedPath] = if is_shell {
            &bash_writes
        } else if LOOP_WRITE_TOOLS.contains(&tool_name) {
            &paths
        } else {
            &[]
        };
        if let Some(matchers) = &read_only_matchers
            && let Some(path) = written.iter().find(|p| p.matches_any(matchers))
        {
            return Some(self.read_only_violation(&path.raw));
        }

        // FR-022: every file-operation path must be inside the scope
        // boundaries when they are configured. Without them the scope is the
        // working directory: file tools may not touch a path outside it, and
        // bash may not write outside it (running or reading a program such as
        // `/usr/bin/env` is not a file operation of the loop's).
        match &scope_matchers {
            Some(matchers) => {
                // Every path token and every shell write target must be inside
                // the scope globs. The path-token scan only keeps tokens
                // containing `/`, so a bare relative write target
                // (`echo pwn > out.txt`) would otherwise pass.
                let violation = if is_shell {
                    paths
                        .iter()
                        .chain(bash_writes.iter())
                        .find(|p| !p.matches_any(matchers))
                } else {
                    paths.iter().find(|p| !p.matches_any(matchers))
                };
                if let Some(path) = violation {
                    return Some(self.scope_violation(&path.raw));
                }
            }
            None => {
                let checked: &[ResolvedPath] = if is_shell { &bash_writes } else { &paths };
                if let Some(path) = checked.iter().find(|p| p.relative.is_none()) {
                    return Some(Self::working_dir_violation(&path.raw, working_dir));
                }
            }
        }

        None
    }
}

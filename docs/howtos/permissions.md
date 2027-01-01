# How-To: Permissions, Autopilot, and YOLO Mode

codemason gives an AI agent direct access to your filesystem, shell, network,
and version-control systems. The permissions system is the defense-in-depth
layer that decides whether each tool call is **allowed**, **denied**, or must
**ask** the user for interactive confirmation before it runs.

This guide covers every part of that pipeline:

- The permission rule schema and how rules are evaluated
- File and directory access controls
- The 7-layer bash security model
- Autopilot mode (autonomous, auto-approving operation)
- YOLO mode (bypass all safety checks)
- The interactive permission dialog (GUI and HTTP)
- Hardwired auto-approve rules
- Configuration reference and worked examples

> **Scope:** Permission rules, bash safety, autopilot, YOLO, and the
> permission dialog. For the full tool catalog see `docs/howtos/tools/INDEX.md`.
> For custom agent definitions (which carry their own permission rules) see
> `docs/howtos/custom-agents.md`. For lifecycle hooks that can also veto
> tool calls see `docs/howtos/hooks.md`. For the GUI walkthrough see
> `docs/howtos/tutorial.md`.

---

## Table of Contents

- [1. Overview](#1-overview)
- [2. Permission Rule Schema](#2-permission-rule-schema)
- [3. Permission Categories](#3-permission-categories)
- [4. File and Directory Access Control](#4-file-and-directory-access-control)
- [5. The 7-Layer Bash Security Model](#5-the-7-layer-bash-security-model)
- [6. Autopilot Mode](#6-autopilot-mode)
- [7. YOLO Mode](#7-yolo-mode)
- [8. The Interactive Permission Dialog](#8-the-interactive-permission-dialog)
- [9. HTTP Server Permission Flow](#9-http-server-permission-flow)
- [10. Hardwired Auto-Approve Rules](#10-hardwired-auto-approve-rules)
- [11. Configuration Reference](#11-configuration-reference)
- [12. Custom Agent Permission Rules](#12-custom-agent-permission-rules)
- [13. Slash Commands](#13-slash-commands)
- [14. Worked Examples](#14-worked-examples)

---

## 1. Overview

Every tool call in codemason passes through a permission check before it
executes. The check is performed by `PermissionChecker` (defined in
`crates/codemason-config/src/permission.rs` and re-exported via
`crates/codemason-agent/src/permission/mod.rs`) and the session processor's
`check_permission_with_prompt` helper (defined in
`crates/codemason-agent/src/session/permissions.rs`).

The decision flow has five stages, applied in order:

```
Tool Call
   │
   ▼
1. Hardwired rules      ── codeindex, team, task, agent, AskUserQuestion, model_info tools auto-approve
   │
   ▼
2. Auto-approve flags   ── --yes / auto_approve / YOLO short-circuit to Allow
   │
   ▼
3. Directory lists     ── /dirs allowlist/denylist (glob patterns)
   │
   ▼
4. PermissionChecker     ── configured ruleset (last-match-wins)
   │
   ▼
5. Interactive prompt   ── if the result is "Ask", show the dialog
```

Each stage can short-circuit the pipeline. If any stage returns **Allow** or
**Deny**, later stages are skipped. Only when the result is **Ask** does the
agent publish a `PermissionRequested` event and wait for the user to respond.

The five-stage pipeline is implemented in
`check_permission_with_prompt` (`crates/codemason-agent/src/session/permissions.rs`):

```rust
pub async fn check_permission_with_prompt(
    checker: &Arc<RwLock<PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    permission: &str,
    resource: &str,
    tool_name: &str,
    auto_approve: bool,
) -> Result<PermissionAction>
```

---

## 2. Permission Rule Schema

A permission rule maps a **permission category** and a **glob pattern** to an
**action**. The key depends on the file:

| File | Key |
|------|-----|
| `codemason.json` | `permission`, also inside an `agent.<name>` entry. `permissions` is ignored without a warning |
| Custom agent profile (OASF `.json` or `.md`) | `permissions` |

Put `allow` rules in your global config. In a project's `codemason.json` they are
dropped, so that a cloned repository cannot grant itself permissions; its `ask` and
`deny` rules do apply. The project can only make your rules stricter: yours and those of the
project are evaluated apart, and the stricter answer counts. An `agent.<name>` entry there
replaces your entry of that name, except your `deny` rules, which stay. A `default_agent`
there does not count if you chose a default agent other than `general`, or if yours has `deny`
rules.

**A pattern is compared with the file, not with the path as the agent writes it.**
`secrets/**` matches `secrets/key`, `./secrets/key`, `docs/../secrets/key`,
`/home/me/project/secrets/key` and the folder `secrets` itself. You can write a pattern relative
to the working folder, with `../` or as an absolute path. A pattern without such a start, as
`**/docs/**`, is about folders in the working folder, not about where that folder is. If a path goes through a symlink, the link and the
file it leads to are both checked, and the stricter answer counts. Every file of a call is
checked: `copy_file` needs `read` for its source and `edit` for its destination, `move_file`
needs `edit` for both, `diff_files` needs `read` for both, and `pdf_write` needs `read` for its
pictures. A file that can be moved out of a folder can be read afterwards, so deny `edit` too.

What such a rule does not stop:

- **Searches from a folder above.** `Grep` or `Glob` on the whole project still finds files in
  `secrets/`.
- **Moving a folder above.** With `deny config/secrets/**`, `move_file` can still rename `config`.
- **An absolute pattern that itself goes through a symlink.** Write the real path.
- **Shell commands.** `cat secrets/key` is checked as `cat` (see below).

### Rule Object

```json
{
  "permission": "<category>",
  "pattern": "<glob>",
  "action": "<allow|deny|ask>"
}
```

| Field         | Type   | Description                                                       |
|---------------|--------|-------------------------------------------------------------------|
| `permission`  | string | Operation category (e.g. `"read"`, `"edit"`, `"bash"`, `"web"`).  |
| `pattern`     | string | Glob pattern matched against the resource: a path or URL, or for `bash` the program name (see below). `"**"` matches all. An `allow` or `ask` rule without a pattern is ignored; a `deny` rule without one matches all. |
| `action`      | string | What to do when the rule matches: `allow`, `deny`, or `ask`.      |

The Rust struct lives in `crates/codemason-config/src/permission.rs`
(re-exported through `crates/codemason-agent/src/permission/mod.rs`):

```rust
pub struct PermissionRule {
    pub permission: Permission,
    pub pattern: Option<String>,
    pub action: PermissionAction,
}

pub enum PermissionAction {
    Allow,
    Deny,
    Ask,
}
```

### Bash Rules Match the Program Name Only

A command is split at `&&`, `||`, `;`, `|`, `&` and newlines, and each part is checked
by its **first word**. `git status --short` is checked as `git`, so the pattern `git`
matches it, and `git status`, `git status*` and `git *` never match anything:

```json
{ "permission": "bash", "pattern": "git", "action": "allow" }
```

This allows every `git` command, `git push` included. To block some of them, add their
text to `bash.denylist`, which is compared with the whole command
(see [14.5](#145-selective-bash-access)).

### Evaluation: Last-Match-Wins

Rules are evaluated **top-to-bottom**, and the **last matching rule** wins.
This is the opposite of first-match-wins systems and is important for writing
rules correctly. Put general rules first and specific overrides last.

```json
"permission": [
  { "permission": "edit", "pattern": "**",      "action": "ask"   },
  { "permission": "edit", "pattern": "src/**",  "action": "allow" },
  { "permission": "edit", "pattern": "secrets/**", "action": "deny" }
]
```

With the above ruleset:

- Editing `README.md` matches the first rule (`**`) → **ask**
- Editing `src/main.rs` matches the first rule (`**`) then the second
  (`src/**`) → **allow** (last match wins)
- Editing `secrets/api.key` matches all three rules; the last match
  (`secrets/**`) → **deny**

If **no rule matches**, the default action is **Ask**.

### Wildcard Rules

A rule with `permission: "*"` applies to **all** permission categories. They
count at their place in the list like any other rule: the last match wins.

```json
{ "permission": "*", "pattern": "**", "action": "allow" }
```

### Always-Grants (Runtime)

When the user presses **`a`** (allow always) in the permission dialog, the
checker records a permanent "always allow" grant via `record_always`. This
grant takes precedence over all ruleset entries and persists for the lifetime
of the checker (i.e. the session).

```rust
checker.record_always("edit", "src/**");
// All future edit operations on src/** are auto-approved
```

---

## 3. Permission Categories

Every tool declares a `permission_category()` string that identifies what
kind of operation it performs. The `Permission` enum normalizes both flat
names (`"read"`) and namespaced categories (`"file:read"`) to the same
variant, so rules keyed on `"read"` match tools that report `"file:read"`.

### Standard Categories

| Category string      | Permission variant      | Typical tools                           |
|----------------------|------------------------|-----------------------------------------|
| `read`, `file:read`  | `Permission::Read`     | `read`, `Glob`, `Grep`, `list`, `file_info`, `diff_files` |
| `Edit`, `file:write` | `Permission::Edit`     | `Write`, `create`, `Edit`, `multi_edit`, `append_to_file`, `rm`, `move_file`, `copy_file`, `make_directory`, `patch`, `apply_patch` |
| `bash`, `bash:execute` | `Permission::Bash`   | `Bash`, `bash_reset`, `bg`              |
| `web`                | `Permission::Web`      | `webfetch`, `websearch`, `mf_fetch`, `mf_search`, `mf_crawl`, `mf_screenshot` (registered only when a drivable headless browser is present; spec `openhands` FR-029) |
| `network:fetch`      | `Permission::Web`     | `http_request` |
| `plan`, `EnterPlanMode` | `Permission::PlanEnter`| `EnterPlanMode`                            |
| `task`               | `Permission::Task`     | `TaskCreate`, `TaskUpdate`, `TaskGet`, `TaskList` |
| `git:read`           | `Permission::Custom`   | `git_status`, `git_log`, `git_diff`, `git_show`, `git_branch` |
| `git:write`          | `Permission::Custom`   | `git_add`, `git_commit`, `git_push`, `git_checkout`, `git_merge`, `git_reset`, `git_tag` |
| `github:read`        | `Permission::Custom`   | `github_list_issues`, `github_get_issue`, `github_list_prs` |
| `github:write`       | `Permission::Custom`   | `github_create_issue`, `github_create_pr`, `github_merge_pr` |
| `gitlab:read`        | `Permission::Custom`   | `gitlab_list_issues`, `gitlab_list_mrs` |
| `gitlab:write`       | `Permission::Custom`   | `gitlab_create_mr`, `gitlab_merge`      |
| `codeindex:read`     | `Permission::Custom`   | `codeindex_search`, `codeindex_symbols`, `codeindex_references` |
| `codeindex:write`    | `Permission::Custom`   | `codeindex_reindex`                     |
| `team:manage`        | `Permission::Custom`   | `team_create`, `team_spawn`, `team_cleanup`, `team_task_cancel`, `team_assign_task` |
| `team:communicate`  | `Permission::Custom`   | `team_message`, `team_broadcast`, `team_read_messages` |
| `agent:spawn`        | `Permission::Custom`   | `new_agent`                              |
| `agent:control`      | `Permission::Custom`   | `cancel_agent`, `wait_agents`            |
| `agent:read`         | `Permission::Custom`   | `list_agents`                            |
| `mcp`                | `Permission::Custom`   | `mcp_tool`                               |
| `workflow:draft`     | `Permission::Custom`   | `workflow_read`, `workflow_draft`, `workflow_propose` (desktop app only; never ask, also not with an `ask` rule; a `deny` rule refuses them, except in YOLO mode or with automatic approval (`--yes`), which skip the general deny rules) |
| `none`               | (no permission needed) | `think`, `agent_complete`                |

The `Permission` enum is defined in `crates/codemason-config/src/permission.rs`
(re-exported through `crates/codemason-agent/src/permission/mod.rs`):

```rust
pub enum Permission {
    Read,
    Edit,
    Bash,
    Web,
    Question,
    PlanEnter,
    PlanExit,
    Task,
    ExternalDirectory,
    DoomLoop,
    Custom(String),
}
```

The `From<&str>` implementation normalizes namespaced categories. For example,
`"file:write"` strips the namespace prefix and maps to `Permission::Edit`,
while `"git:write"` (which has no standard variant) becomes
`Permission::Custom("git:write")`. Both the exact custom string and the
normalized form are checked during rule evaluation, so a rule keyed on
`Permission::Edit` matches a tool reporting `"file:write"`.

### A category is permission vocabulary, not a tool name

A category is derived from *what a tool does*, independently of the name that
tool is registered under (FR-028). The rename (spec `uniformtools` FR-023) moved
thirteen tool *names*; it moved no category, so a rule you wrote against one
keeps governing the tool:

```json
{ "permission": "bash", "action": "allow", "pattern": "git" }
```

still allows the tool now called `Bash`, and

```json
{ "permission": "ask_user", "action": "allow", "pattern": "**" }
```

still allows the tool now called `AskUserQuestion`.

Both of those read like a missed migration and are the requirement. The rename
took the tool names to Claude Code's spellings; the families `bash` and
`ask_user` are codemason's own permission vocabulary and are unchanged, which is
why `permission_category()` still reports `bash:execute` for `Bash` and
`ask_user` for `AskUserQuestion`. `specs/uniformtools/T-041-BASELINE.md` records
32 distinct categories across the registry, before and after the rename; spec
`agentssetup` FR-005 later grew that to 33 by giving `list_agents` the
`agent:read` category it previously lacked (it reported `none`, which is what a
tool with no category reports - see the table above).

### Default Permission Ruleset

Built-in agents ship with a default ruleset (defined in
`crates/codemason-agent/src/agent/mod.rs`):

```rust
pub fn default_permissions() -> PermissionRuleset {
    vec![
        rule(Permission::Read, "**", PermissionAction::Allow),
        rule(Permission::Edit, "**", PermissionAction::Ask),
        rule(Permission::Bash, "*", PermissionAction::Ask),
        rule(Permission::Web, "*", PermissionAction::Ask),
        rule(Permission::PlanEnter, "*", PermissionAction::Ask),
        rule(Permission::Task, "*", PermissionAction::Allow),
        // Auto-approve the six codeindex read/index tools...
        rule(Permission::Custom("tool:codeindex_search".into()), "*", PermissionAction::Allow),
        rule(Permission::Custom("tool:codeindex_symbols".into()), "*", PermissionAction::Allow),
        // ... (codeindex_references, _dependencies, _status, _reindex)
        // ... plus model_info
        rule(Permission::Custom("tool:model_info".into()), "*", PermissionAction::Allow),
    ]
}
```

Agents that are meant only for reading (like the `ask` preset) have a stricter ruleset. It is
not checked when a tool runs either (see [section 12](#12-custom-agent-permission-rules)):

```rust
fn read_only_permissions() -> PermissionRuleset {
    vec![
        rule(Permission::Read, "**", PermissionAction::Allow),
        rule(Permission::Edit, "**", PermissionAction::Deny),
        rule(Permission::Bash, "*", PermissionAction::Deny),
    ]
}
```

### `desk_look`: looking at windows

On Linux a model can look at windows that you share with `/desk on`. The permission is
`desk_look`, and the pattern is the name that you gave the window. Without a rule the model may
look, because you chose the window yourself. To be asked each time, and never for "Mail":

```json
{
  "permission": [
    { "permission": "desk_look", "pattern": "**", "action": "ask" },
    { "permission": "desk_look", "pattern": "Mail", "action": "deny" }
  ]
}
```

YOLO and `--yes` skip these rules, as they do for other tools. `deny` rules in an agent file hold
there too. To be sure that no model sees a window, do not share it.

A desktop step of a workflow goes by these rules too, judged once when it starts. Each of its actions
is asked as `desk_act`, which no rule, YOLO or `--yes` answers.

No rule turns `DESK` on; only you can, with the button in its dialog.

---

## 4. File and Directory Access Control

File operations get extra scrutiny because they can modify or delete your
work. Three independent mechanisms guard file access.

### 4.1 Working-Directory Auto-Read

Read operations (`file:read`, `read`) on paths **inside the current working
directory** are auto-approved without any ruleset check. This is implemented
in `check_permission_with_prompt`:

```rust
if permission == "file:read" || permission == "read" {
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(resource_path) = std::path::Path::new(resource).canonicalize() {
            if resource_path.starts_with(&cwd) {
                return Ok(PermissionAction::Allow);
            }
        } else if !resource.starts_with('/') && !resource.starts_with("..") {
            // Relative path within project, not yet created
            return Ok(PermissionAction::Allow);
        }
    }
}
```

This means the agent can freely read any file under the project root without
prompting. Reads of absolute paths outside the project (e.g. `/etc/passwd`)
or relative paths starting with `..` fall through to the ruleset.

### 4.2 Directory Allowlist / Denylist (`/dirs`)

The `dirs` config block provides glob-pattern allow/deny lists for file
operations. These are checked **before** the permission ruleset and take
precedence over it. Denylist entries always win over allowlist entries.

Defined in `crates/codemason-config/src/dir_lists.rs` and configured in
`codemason.json`:

```json
{
  "dirs": {
    "allowlist": ["src/**/*.rs", "docs/**/*.md"],
    "denylist": ["secrets/**", "*.env", ".ssh/**"]
  }
}
```

| List       | Match type  | Effect                                            |
|------------|------------|---------------------------------------------------|
| `allowlist`| glob       | File ops matching → auto-allow (no prompt)       |
| `denylist` | glob       | File ops matching → auto-deny (no prompt)         |

**Precedence:** denylist > allowlist > working-directory auto-read >
ruleset.

### 4.3 Built-in Denylist

A built-in denylist blocks access to system-critical directories on all
platforms. These patterns are always active and cannot be overridden by
user config (they are checked first):

```rust
pub const BUILTIN_DENYLIST: &[&str] = &[
    // Linux system directories
    "/bin/**", "/sbin/**", "/boot/**", "/dev/**",
    "/proc/**", "/sys/**", "/etc/**",
    "/usr/bin/**", "/usr/sbin/**", "/usr/lib/**",
    "/lib/**", "/lib64/**",
    // macOS system directories
    "/System/**", "/Library/**", "/Applications/**", "/private/**",
    // Windows system directories
    "C:/Windows/**", "C:/Program Files/**", "C:/Program Files (x86)/**",
];
```

The built-in allowlist is currently empty by design — it can be extended
with commonly safe patterns like `target/**` or `.git/**` in future
releases.

### 4.4 Directory Escape Prevention (Bash Layer 3)

Even if a bash command passes all other checks, it is rejected if it
attempts to `cd` or `pushd` outside the working directory. See
[Section 5](#5-the-7-layer-bash-security-model) for details.

### 4.5 Path Normalization

Before a rule or a `dirs` list is asked, the path of a file is resolved: `.` and `..` are
removed, and symlinks are followed (`places` in
`crates/codemason-agent/src/session/rule_paths.rs`). An "Always" answer is stored for the
resolved path. The guard that keeps tools in the working directory is separate code, and it
resolves paths too.

---

## 5. The 7-Layer Bash Security Model

Before a shell command reaches the permission system, the `BashTool`
(`crates/codemason-tools-core/src/bash.rs`) validates it through seven layers in
this order; any rejection stops execution. The layer-by-layer reference
(`SAFE_COMMANDS`, `BANNED_COMMANDS`, the denied lists, examples) lives in
[bash.md - The seven-layer security model](bash.md#the-seven-layer-security-model).

| Order | Layer | Bypassed by YOLO | Bypassed by allowlist |
| ----- | ----- | ---------------- | --------------------- |
| 1 | [Safe-command whitelist](bash.md#layer-1--safe-command-whitelist) | - | - |
| 2 | [Banned commands](bash.md#layer-2--banned-commands) | yes | **yes** |
| 3 | [Directory-escape prevention](bash.md#layer-3--directory-escape-prevention) | no | no |
| 4 | [Syntax validation](bash.md#layer-4--syntax-validation) | no | no |
| 5 | [Denied commands & patterns](bash.md#layer-5--denied-commands--patterns) | yes | no |
| 6 | [User denylist](bash.md#layer-6--user-denylist) | yes | no |
| 7 | [Obfuscation detection](bash.md#layer-7--obfuscation-detection) | yes | no |

How the layers meet the permission system:

- **Layer 1 only skips the prompt.** A whitelisted command (`SAFE_COMMANDS` in
  `crates/codemason-tools-core/src/bash.rs`; prefix matched, never one containing a
  shell separator or redirection) is
  auto-approved at the permission check but still runs every later layer.
  `git`, `cargo`, `npm`, interpreters and `rm` are not on the list, so they
  always reach the permission check.
- **The allowlist only exempts Layer 2.** `/bash add allow curl` (or a
  `bash.allowlist` entry) re-enables a banned tool without YOLO mode; it does
  not exempt the command from Layers 5-7.
- **The denylist is Layer 6.** `/bash add deny <pattern>` (or a
  `bash.denylist` entry) rejects any command containing the pattern.
- `/bash` changes persist immediately to `~/.config/codemason/codemason.json` and
  apply to all projects; see
  [bash.md - The `/bash` slash commands](bash.md#the-bash-slash-commands).
- After all seven layers pass, the command goes to the permission check
  (`PermissionChecker` plus the interactive prompt) like any other tool call.

### YOLO Interaction with Bash Layers

When YOLO mode is enabled, Layers 2, 5, 6 and 7 are **bypassed** (the command
is logged as a warning but allowed to run). Layer 1 (safe whitelist), Layer 3
(directory escape) and Layer 4 (syntax validation) remain active even in YOLO
mode. See [Section 7](#7-yolo-mode).
---

## 6. Autopilot Mode

Autopilot mode lets the agent run autonomously without requiring user
approval for each step. It is designed for long-running, low-risk tasks where
you want to step away and let the agent work.

### 6.1 Enabling Autopilot

Use the `/autopilot` slash command in the GUI:

```
/autopilot on
```

Optional flags limit resource consumption:

| Flag              | Description                                  |
|-------------------|----------------------------------------------|
| `--max-tokens N`  | Stop after consuming N tokens total           |
| `--max-time N`     | Stop after N seconds of wall-clock time        |

```
/autopilot on --max-tokens 50000
/autopilot on --max-time 600
/autopilot on --max-tokens 100000 --max-time 1800
```

Check the current state:

```
/autopilot status
```

Disable:

```
/autopilot off
```

### 6.2 How Autopilot Works

When autopilot is enabled, the GUI state machine (defined in
`crates/codemason-app-core/src/app/state.rs` and `event_handler.rs`) automatically
sends a continuation prompt after each agent turn ends without the agent
calling `agent_complete`:

```rust
// After the agent finishes a turn without calling agent_complete:
if self.autopilot_enabled && *reason != FinishReason::Cancelled {
    // Check time limit
    let time_exceeded = self.autopilot_time_limit_secs
        .and_then(|limit| {
            self.autopilot_started_at
                .map(|s| s.elapsed().as_secs() >= limit)
        })
        .unwrap_or(false);

    if time_exceeded {
        // Stop autopilot
    } else {
        // Schedule a continuation on the next render tick
        self.autopilot_pending_continue = Some(
            "Continue working on the task. When fully done, call agent_complete with a summary.".to_string()
        );
    }
}
```

The continuation prompt is dispatched on the next render tick via
`poll_autopilot_continue()`, which checks that the agent is not already
processing and that no `TaskCompleted` event was received.

### 6.3 Autopilot and Permissions

Autopilot does **not** bypass the permission system by itself. It relies on
the existing permission rules to decide whether each tool call is allowed.
If a tool call requires interactive confirmation (action = `Ask`), the
permission dialog still appears and autopilot pauses until the user
responds.

To run fully autonomously without any prompts, combine autopilot with one of:

- **`--yes` CLI flag** — auto-approves all permissions without checking
  rules or prompting (sets `auto_approve = true` on the session processor)
- **YOLO mode** — bypasses the bash banned/denied/obfuscation checks and the
  user bash denylist (see [Section 7](#7-yolo-mode)); directory-escape and
  syntax validation still apply
- **Permissive ruleset** — configure `allow` rules for the categories the
  agent needs (e.g. `"edit": "allow"` for `src/**`)

The SPEC.md describes the interaction:

> Permissions: auto-approve — Only within allowed rule set

### 6.4 Autopilot Completion

Autopilot ends when any of the following occur:

| Trigger                          | Effect                                     |
|----------------------------------|--------------------------------------------|
| Agent calls `agent_complete`     | Autopilot stops, status bar shows "task complete" |
| `--max-tokens` budget exceeded   | Autopilot stops with "token limit reached"  |
| `--max-time` limit exceeded      | Autopilot stops with "time limit reached"   |
| User runs `/autopilot off`       | Autopilot stops, returns to interactive mode |
| User presses `Esc`              | Cancels the running agent and autopilot     |

When the agent signals completion via `agent_complete`, the GUI receives a
`TaskCompleted` event and suppresses any pending continuation:

```rust
// Exit autopilot mode on task completion
if self.autopilot_enabled {
    self.autopilot_enabled = false;
    self.autopilot_started_at = None;
    self.autopilot_pending_continue = None;
    self.status = "task complete".to_string();
}
```

### 6.5 Status Bar Indicator

The status bar shows the autopilot state as `AutoPilot` with a green
(enabled) or red (disabled) indicator:

```
AutoPilot:●
```

See `docs/howtos/tutorial.md` for the full status bar layout.

---

## 7. YOLO Mode

YOLO mode is the nuclear option: it bypasses **all** command validation and
tool restrictions. It is intended for trusted local environments where you
control the agent and its inputs completely.

### 7.1 What YOLO Bypasses

When YOLO mode is enabled (defined in `crates/codemason-config/src/yolo.rs`),
the following safety checks are skipped:

| Check                              | Bypassed? | Notes                                    |
|------------------------------------|-----------|------------------------------------------|
| Bash banned commands (Layer 2)    | Yes       | curl, wget, nc, nmap, etc. allowed       |
| Bash denied commands (Layer 5)     | Yes       | mkfs, insmod, useradd, etc. allowed      |
| Bash denied patterns (Layer 5)     | Yes       | rm -rf /, sudo, dd if=, etc. allowed     |
| User bash denylist (Layer 6)       | Yes       | User-defined deny patterns ignored       |
| Obfuscation detection (Layer 7)    | Yes       | base64\|bash, eval$(), `$'\\xNN'` allowed    |
| Interactive permission prompts     | Yes       | All tools auto-approve                   |
| Safe command whitelist (Layer 1)  | No        | Still checked (but has no blocking effect) |
| Directory escape check (Layer 3)   | No        | Still enforced                           |
| Syntax validation (Layer 4)        | No        | Still enforced                           |

The bypass is implemented as early returns in the Bash tool and
`check_permission_with_prompt`:

```rust
// In BashTool::execute:
if contains_banned_command(command) {
    if codemason_config::yolo::is_enabled() {
        tracing::warn!("YOLO mode: allowing banned command tool");
    } else if codemason_config::bash_lists::is_allowlisted(command) {
        tracing::info!("Banned command allowed by user allowlist");
    } else {
        bail!("Command rejected: uses banned external tool ...");
    }
}

// In check_permission_with_prompt:
if codemason_config::yolo::is_enabled() {
    return Ok(PermissionAction::Allow);
}
```

### 7.2 Enabling YOLO Mode

There are two ways to enable YOLO mode:

**1. Slash command (GUI):**
```
/yolo
```

**2. Keyboard shortcut (GUI):**
```
Alt+Y
```

**2. CLI flag (permission auto-approve only):**
```bash
codemason --yes
# or the alias:
codemason --no-prompt
```

> **Note:** `--yes` is *not* YOLO mode. It sets `auto_approve = true` on the
> session processor, which short-circuits `check_permission_with_prompt`
> before any rules are checked — but it does **not** set the YOLO flag, so
> the bash security layers (banned commands, denied patterns, obfuscation
> detection, user denylist) remain enforced. It does not persist to config —
> it only lasts for the current session.

The `/yolo` slash command and `Alt+Y` shortcut toggle the persistent YOLO
flag, which is saved to the **user-global** `codemason.json`
(`~/.config/codemason/codemason.json`) and restored on the next startup.

### 7.3 Automatic sub-agent scope

There is a **second, narrower** way to get the prompt bypass, and it needs no
flag: an unattended sub-agent run (`agent.mode == Subagent` - `new_agent`
foreground, background or detached, `/spawn`, scheduled jobs, server) whose tool can
*write* skips the interactive prompt, whatever the global `/yolo` flag says.

A sub-agent has no attached user, so a prompt is not a safeguard there - the
call would wait out the watchdog and the run would be lost. The scope is a
per-turn function of the run's own offered tool surface:

- `subagent_yolo_bypasses_prompt(agent_is_subagent, write_capable_tools, tool)`
  decides the call; `write_capable_tools` is built once per turn by
  `SessionProcessor::write_capable_tools` from the run's model-facing
  definitions.
- A tool is write-capable unless its `permission_category()` is in
  `READ_ONLY_PERMISSION_CATEGORIES` (`file:read`, `codeindex`, `web`,
  `web:read`, `network`, `model`, `model:read`, `shell:open`, `memory:read`,
  `spec:read`, `skill:read`, `git:read`, `github:read`, `gitlab:read`,
  `scheduled:read`, `agent:read`, `team:read`, `task`, `system`). An uncategorised
  (`none`) tool is write-capable, because it bypasses the permission layer
  entirely.
  The failure mode of a missing entry is silent and unsafe: a forgotten read
  category is treated as write-capable, so a pure inspection run is handed the
  YOLO *write* scope instead of the ordinary prompt policy. `git:read`,
  `github:read`, `gitlab:read`, `scheduled:read`, `agent:read`, `team:read`,
  `model:read`, `web:read`, `task` and `system` were all missing once and are
  now listed. `tests/test_read_only_permission_categories.rs` keeps the list
  honest from both directions: every registry tool's category must be a known
  category (a typo such as `git:reed` fails loudly), the named read surfaces
  must classify read-only, and the named write surfaces must still classify
  write-capable. `team:tasks` stays write-capable because `team_task_claim` and
  `team_task_complete` share it with the read-only `team_task_list`.
- **Runs that are offered only read tools get nothing**: a loop restricted to
  reads resolves to an empty set and keeps the ordinary prompt policy.
- **Only the prompt is skipped.** The loop tool-set restriction, the path
  guards, the 7-layer bash `is_safe_command` stage (which runs *before* the
  prompt), the tool-repeat guard, every pre-tool hook and an explicit policy
  `Deny` still apply, and a forced destructive-action checkpoint still prompts
  (FR-024).
- The **process-wide** parts of YOLO in the table above (banned commands,
  denied patterns, obfuscation detection, the dynamic-context allowlist and MCP
  config validation) are still governed by the single global flag: a sub-agent
  run does not enable them on its own.
- **A prompt a sub-agent still raises reaches you** (owner decision D-01): a
  read-only call with no matching rule, or a forced checkpoint, is queued in
  the dialog of the open session that spawned the sub-agent - walking up
  through any intermediate sub-agents, even finished ones - and the dialog
  says `Asked by sub-agent <name>` beside any command or diff preview (the
  description also starts with `[sub-agent <name>]`). A sub-agent of a
  background session queues there and shows when you switch to it. Your reply
  goes back to the sub-agent, and a reply from another surface closes the
  queued request.

- **Workflow agent steps** are sub-agent runs, so they follow this rule: they
  can edit files and run commands without asking, deny rules still apply (in
  `permission`, and in `agent.<name>.permission` for the agent of the step), and
  `cdmn workflow run` lists the agents and commands before it starts. A
  workflow *command* step is not a sub-agent: it is judged as a `Bash` call of
  the default agent, asks in the app, and in a shell fails at once unless a rule
  or `--yes` allows it. `--yes` and YOLO skip the general deny rules, but those
  under `agent.<name>.permission` in `codemason.json` and in the agent's profile file
  still hold: for a command step those of the default agent, for an agent step those
  of its agent. See SPEC.md section 19H.5.

### 7.4 Persistence

YOLO is a user-only toggle, so it is always written to the user-global config
- never the project-local `.codemason/codemason.json`. Project config is untrusted
repository content whose `yolo` key is stripped by `Config::merge_project`
(SECTASKS T-011), so a project-file write could never round-trip on the next
load (and would let a repo turn YOLO on for a reviewer). YOLO state is
persisted via `persist_yolo`, which delegates to the runtime-flag helper's
`persist_to_global`:

```rust
pub fn persist_yolo(enabled: bool) -> anyhow::Result<()> {
    // RuntimeFlag::persist_to_global: set the single top-level `yolo` key in
    // the raw global file, preserving every other key, then write atomically.
    YOLO_MODE.persist_to_global(enabled)
}
```

The `persist_to_global` path goes through `Config::set_global_bool_key`, which
reads the global file as raw JSON, sets the one key, and writes it back through
the atomic write helper (temp file + `fsync` + rename). It deliberately does
*not* re-serialise the merged `Config`, so the project overlay and any key the
running build does not model are never folded into the user's global file.

The `yolo` field in `codemason.json`:

```json
{
  "yolo": false
}
```

On startup, `sync_from_config()` reads this field and sets the runtime
flag:

```rust
pub fn sync_from_config() {
    let enabled = crate::config::Config::load()
        .map(|c| c.yolo)
        .unwrap_or_default();
    set_enabled(enabled);
}
```

### 7.5 Jobs That Run a Workflow

A [scheduled job](slashcommands/scheduled.md) that runs a workflow has nobody to ask. These
rules count for its steps, sub-agents and teammates, in every process and also after you
answered an approval:

| Rule | Counts |
| ---- | ------ |
| Your user config | Yes |
| `.codemason/codemason.json` of the job's folder | Yes, except its `allow` rules. It cannot loosen yours |
| `agent.<name>.permission` with `deny` | Yes, also with YOLO or `--yes` |
| Other deny rules | Yes, but not with YOLO or `--yes`, and not for a command made up only of programs on the safe list |
| `permissions` with `deny` in the profile file of an agent | Yes, also with YOLO or `--yes` |
| "Always" answers that you gave in the app | No |
| The project that the app was opened in, and a `--config` file | No |

**Trust the folder before you make a job in it.** Its config cannot take away your deny rules,
but the files that the agents read there can mislead them. An `ask` rule does not hold an
agent back that changes files, runs commands or reads inside the folder; use `deny`.

What happens without a rule:

| Step | Without a rule |
| ---- | -------------- |
| Command | Fails, unless all its programs are on the [safe list](#5-the-7-layer-bash-security-model) (`ls`, `cat`, but also `cp`, `mv`, `mkdir`) |
| Agent that changes files or runs commands | Goes ahead, also with an `ask` rule |
| Agent that reads outside the job's folder, fetches or searches the web, or reads with a `git`, `github` or `gitlab` tool | Asks, and is refused after 120 seconds because nobody answers |
| Agent that uses `http_request`, which can also send data | Goes ahead. Deny `web` to stop it |

To keep an agent of such a job from running a program, deny it in your user config:

```json
{
  "agent": {
    "general": {
      "permission": [{ "permission": "bash", "pattern": "git", "action": "deny" }]
    }
  }
}
```

The pattern is compared with the first word of each command, for this agent only. So
`/usr/bin/git`, `sh -c "git push"` and a sub-agent with another name get past this rule.
[WORKFLOWS.md](WORKFLOWS.md#for-a-webhook) has rules for an agent that is meant only to read.

**MCP servers.** Such a job can use only servers from your user config that run as they are
defined there, and none of plugins or connectors.

**This is not a sandbox.** An agent that may write outside the job's folder can change your
config, with your rules, and the database of codemason. Use a
[sandbox backend](sandbox-backends.md) for the project if that matters.

### 7.6 Status Bar Indicator

The status bar shows the YOLO state as `YOLO` with a green (enabled) or
red (disabled) indicator:

```
YOLO:●  (enabled — safety checks bypassed)
YOLO:○  (disabled — normal safety checks)
```

### 7.7 YOLO vs. Autopilot

| Feature             | YOLO Mode          | Autopilot           |
|---------------------|--------------------|--------------------|
| Bypasses bash safety | Yes               | No                 |
| Auto-approves perms  | Yes (all)         | No (respects rules) |
| Auto-continues turns | No                | Yes                |
| Persists to config   | Yes               | No (session only)  |
| Time/token limits    | No                | Yes                |

For fully unattended operation, enable both YOLO and autopilot. For
autonomous operation with safety, use autopilot alone with a permissive
ruleset.

---

## 8. The Interactive Permission Dialog

When the permission system returns **Ask**, the agent publishes a
`PermissionRequested` event on the event bus. The GUI renders a modal dialog
and waits for the user to respond.

### 8.1 Dialog Layout

```
┌─────────────────────────────────────────────────┐
│  ⚠️  Permission Required (1:45 remaining)        │
│                                                  │
│  Permission: file:write                           │
│                                                  │
│  Details:                                         │
│  write: src/main.rs                              │
│                                                  │
│  Press [y] to allow  [a] to always allow  [n] to deny │
│                                                  │
└─────────────────────────────────────────────────┘
```

The dialog is centered, 60% width and 40% height, with a double border and
yellow-on-black styling for emphasis.

### 8.2 Countdown Timer

The dialog displays a live countdown timer (format `M:SS`) that decrements
without requiring keyboard input. The event loop redraws continuously
while the dialog is visible.

- Default timeout: **120 seconds** (2 minutes)
- The countdown follows the request's own wait: the `PermissionRequested`
  event carries `timeout_secs`, so a forced checkpoint counts down its
  `checkpoint_timeout_secs` and a `team:spawn_override` prompt its 5 minutes.
  A request that omits it is shown with the 120-second default
- When the timeout is reached, the dialog shows **`(EXPIRED)`** and the
  request is auto-denied

The timeout is implemented in `check_permission_with_prompt`. The prompt
window defaults to **120 seconds**; on timeout the request is auto-denied.
Loop runs can override the window per run via `--timeout N`, which flows
into `checkpoint_timeout_secs` (`Option<u32>` on the `LoopSpec`; `None`
falls back to the `loop.checkpoint_timeout_secs` config value, default
120):

```rust
// Reply window: loop checkpoint override, else the 120-second default.
let reply_window_secs = if checkpoint_forced {
    checkpoint_timeout_secs
} else {
    120
};
let deadline = tokio::time::Instant::now()
    + tokio::time::Duration::from_secs(u64::from(reply_window_secs));

loop {
    let recv_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
    if recv_timeout.is_zero() {
        debug!("Permission request timeout for {tool_name}");
        return Ok(PermissionAction::Deny);
    }
    // ... wait for reply
}
```

### 8.3 Keyboard Controls

| Key | Action                                          |
|-----|-------------------------------------------------|
| `y` | Allow this single occurrence (decision = Once) |
| `a` | Allow now and for all future matching requests (decision = Always) |
| `n` | Deny the request (decision = Deny)             |

When the user presses `a`, the checker records an always-grant via
`record_always`:

```rust
if allowed && decision == PermissionDecision::Always {
    let mut c = checker.write();
    c.record_always(permission, resource);
}
```

This grant persists for the lifetime of the session and takes precedence
over all ruleset entries.

### 8.4 Queue

If multiple permission requests arrive while one is pending, they are queued
in `permission_queue` (a `VecDeque`). The dialog shows the queue depth:

```
⚠️  Permission Required (1:45 remaining) (3 queued)
```

Requests are displayed one at a time as earlier ones are resolved.

### 8.5 Permission Decision Types

The `PermissionDecision` enum (defined in
`crates/codemason-types/src/permission.rs`) captures the user's response:

```rust
pub enum PermissionDecision {
    Once,    // Allow this single occurrence only
    Always,  // Allow now and for all future matching requests
    Deny,    // Deny the request
}
```

---

## 9. HTTP Server Permission Flow

When running codemason as an HTTP server (`codemason serve`), permission requests
are delivered as SSE events and replies are sent via a REST endpoint.

### 9.1 SSE Event

When a tool needs permission, the server emits a `permission_requested` SSE
event:

```json
{
  "type": "permission_requested",
  "data": {
    "session_id": "abc-123",
    "request_id": "uuid-456",
    "permission": "file:write",
    "description": "write: src/main.rs",
    "options": []
  }
}
```

### 9.2 REST Reply

The frontend replies by POSTing to the permission endpoint:

```
POST /sessions/{id}/permission/{req_id}
Content-Type: application/json

{ "decision": "allow" }
```

Valid decisions:

| Decision | Effect                                           |
|----------|--------------------------------------------------|
| `allow`  | Allow this single occurrence (decision = Once)   |
| `always` | Allow now and for all future matching requests   |
| `deny`   | Deny the request                                  |

The server maps these to `PermissionDecision` values and publishes a
`PermissionReplied` event on the event bus, which unblocks the waiting
`check_permission_with_prompt` call. The event stream then has a
`permission_replied` event whose `decision` is the word that was sent.

See `docs/howtos/teams.md` for how team coordination works over the API,
and the project root `SPEC.md` Section 7 for the full HTTP API reference.

---

## 10. Hardwired Auto-Approve Rules

Some tools are **always auto-approved** and never trigger an interactive
prompt, regardless of the configured ruleset. Most are read-only helpers or
coordinate codemason's own agents and tasks. The three memory tools are not
read-only - `memory_store` and `memory_forget` write - but they touch only
codemason's own SQLite store, never the working tree, and a prompt on each
call would interrupt the user or, on its timeout, discard the memory.
`memory_forget` stays within the session's project unless the operator has
set `memory.cross_project.enabled` and the call itself passes
`cross_project: true`. An explicit `deny` rule does stop them (owner decision
D-02): just before the hardwired approval, a memory tool whose call matches a
`deny` rule is refused. A call no rule denies is approved without a prompt, so
they still never prompt. Rules match the category and the resource, so
`memory_store` and `memory_forget` fall under `write` rules and
`memory_recall` under `read` rules. Their resource comes only from the fields
they read, so an extra `path` or `url` in a call cannot dodge a rule:
`memory_recall` uses its `query`, and `memory_store` and `memory_forget` always
use `tool:memory_store` and `tool:memory_forget`:

```json
{ "permission": "write", "pattern": "tool:memory_forget", "action": "deny" }
```

A blanket `{ "permission": "edit", "pattern": "**", "action": "deny" }` also
stops `memory_store` and `memory_forget`.

Defined in `crates/codemason-agent/src/session/permissions.rs`:

```rust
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

const TASK_TOOLS: &[&str] = &["TaskCreate", "TaskGet", "TaskList", "TaskUpdate"];

const MEMORY_TOOLS: &[&str] = &["memory_store", "memory_recall", "memory_forget"];

const AUTO_APPROVED_AGENT_TOOLS: &[&str] = &[
    "new_agent",
    "cancel_agent",
    "list_agents",
    "wait_agents",
    "agent_complete",
];

pub const EDITOR_TOOLS: &[&str] = &["workflow_read", "workflow_draft", "workflow_propose"];

pub fn is_editor_tool(tool_name: &str) -> bool {
    EDITOR_TOOLS.contains(&tool_name)
}
```

The four `Task*` tools are an explicit list rather than a `task_` prefix test:
a prefix admits any future name starting with those five characters, and it
named a spelling the rename retired.

| Tool family             | Tools                                                     |
|-------------------------|-----------------------------------------------------------|
| Codeindex (read-only)   | `codeindex_search`, `codeindex_symbols`, `codeindex_references`, `codeindex_dependencies`, `codeindex_status`, `codeindex_reindex` |
| Sub-agent management    | `new_agent`, `cancel_agent`, `list_agents`, `wait_agents`, `agent_complete` |
| Team tools              | All tools starting with `team_`                           |
| Task management         | `TaskCreate`, `TaskUpdate`, `TaskGet`, `TaskList`          |
| Structured memory       | `memory_store`, `memory_recall`, `memory_forget`          |
| Interactive question    | `AskUserQuestion`                                                |
| Introspection           | `model_info`, `codemason_info`, `tool_info`, `commands_info`, `autofix_status` |
| Workflow editor (desktop app) | `workflow_read`, `workflow_draft`, `workflow_propose` |

> **Note:** the graph tools (`codeindex_explain`, `codeindex_path`,
> `codeindex_communities`, `codeindex_godnodes`) are **not** in the
> hardwired codeindex list above; they follow the normal permission path.

These tools are checked **first** in `check_permission_with_prompt`, before
any other layer. See `docs/howtos/codeindex.md` for details on the code
index tools and `docs/howtos/teams.md` for the team coordination tools.

---

## 11. Configuration Reference

### 11.1 Configuration Sources

codemason loads configuration with the following precedence (highest first):

1. `--config <PATH>` CLI argument
2. `CODEMASON_CONFIG_CONTENT` environment variable (inline JSON)
3. `CODEMASON_CONFIG` environment variable (path to config file)
4. `.codemason/codemason.json` (or `codemason.jsonc`) in the working directory
5. `~/.config/codemason/codemason.json` (global config)
6. Built-in defaults

Global and project configs are **merged** — the union of all entries is
used. The `permission` rules of all sources are combined, the project's after the
global ones. From a project config, `allow` rules, `yolo` and the `bash` and `dirs`
lists are dropped with a warning in the log.

### 11.2 Permission-Related Config Fields

```jsonc
{
  // Global permission rules applied to all agents
  "permission": [
    { "permission": "edit", "pattern": "src/**", "action": "allow" },
    { "permission": "bash", "pattern": "cargo", "action": "allow" },
    { "permission": "edit", "pattern": "secrets/**", "action": "deny" }
  ],

  // Bash command allow/deny lists (Layers 2 and 6)
  "bash": {
    "allowlist": ["curl", "kubectl"],
    "denylist": ["docker rm", "terraform destroy"]
  },

  // Directory/file path allow/deny lists
  "dirs": {
    "allowlist": ["src/**/*.rs", "docs/**/*.md"],
    "denylist": ["secrets/**", "*.env"]
  },

  // YOLO mode — bypass all command validation and tool restrictions
  "yolo": false
}
```

> **Note:** every registered tool is advertised to the model. Permissions,
> not advertising, control whether a tool call is **allowed** to execute;
> see the rule sections above.

### 11.3 CLI Flags

| Flag           | Alias        | Effect                                          |
|----------------|--------------|-------------------------------------------------|
| `--yes`        | `--no-prompt`| Auto-approve all permissions (session only)     |
| `--config PATH`|              | Override config file path                       |
| `--no-tui`     |              | Run without GUI (plain stdout)                  |

The `--yes` flag sets `auto_approve = true` on the session processor, which
causes `check_permission_with_prompt` to return `Allow` immediately without
checking rules or prompting:

```rust
if auto_approve {
    return Ok(PermissionAction::Allow);
}
```

---

## 12. Custom Agent Permission Rules

Custom agents (OASF `.json` or `.md` profiles) can define their own
`permissions` array. See `docs/howtos/custom-agents.md` for the full custom agent schema.

> **Only `deny` is enforced.** A call that these rules deny is refused, also with YOLO or
> `--yes`. The last matching rule wins, so an `allow` after a `deny` makes an exception to it.
> An `allow` or `ask` does nothing else: whether codemason asks you is decided by `permission` in
> your `codemason.json`.

### 12.1 OASF JSON Example

```json
{
  "modules": [{
    "type": "codemason/agent/v1",
    "payload": {
      "system_prompt": "You are a technical writer...",
      "permissions": [
        { "permission": "read",  "pattern": "**",      "action": "allow" },
        { "permission": "edit",  "pattern": "**",      "action": "ask"   },
        { "permission": "edit",  "pattern": "docs/**", "action": "allow" },
        { "permission": "edit",  "pattern": "**/*.md", "action": "allow" },
        { "permission": "bash",  "pattern": "**",      "action": "deny"  }
      ]
    }
  }]
}
```

### 12.2 Markdown Profile Example

```markdown
---
name: security-reviewer
permissions:
  - { permission: read, pattern: "**", action: allow }
  - { permission: edit, pattern: "**", action: deny }
  - { permission: bash, pattern: "**", action: deny }
---

You are a security-focused code reviewer...
```

### 12.3 Common Patterns

**Read-only reviewer:**
```json
"permissions": [
  { "permission": "read", "pattern": "**", "action": "allow" },
  { "permission": "edit", "pattern": "**", "action": "deny" },
  { "permission": "bash", "pattern": "**", "action": "deny" }
]
```

**Docs-only writer:**
```json
"permissions": [
  { "permission": "read", "pattern": "**",      "action": "allow" },
  { "permission": "edit", "pattern": "**",      "action": "ask"   },
  { "permission": "edit", "pattern": "docs/**", "action": "allow" },
  { "permission": "edit", "pattern": "**/*.md", "action": "allow" },
  { "permission": "bash", "pattern": "**",      "action": "deny"  }
]
```

**Full-access coder (with confirmation):**
```json
"permissions": [
  { "permission": "read", "pattern": "**", "action": "allow" },
  { "permission": "edit", "pattern": "**", "action": "ask"   },
  { "permission": "bash", "pattern": "**", "action": "ask"   }
]
```

---

## 13. Slash Commands

### 13.1 `/bash` — Bash Command List Management

```
/bash show                              Show all command lists
/bash add allow <cmd>                   Allow a banned command prefix
/bash add deny <pattern>                Block any command containing <pattern>
/bash remove allow <cmd>                Remove from allowlist
/bash remove deny <pattern>             Remove from denylist
/bash help                              Show help

# Changes are written to ~/.config/codemason/codemason.json and apply to all projects
```

### 13.2 `/dirs` — Directory/File Permission Management

```
/dirs show                              Show allowlist and denylist
/dirs add allow <pattern>               Add a glob pattern to auto-allow
/dirs add deny <pattern>                Add a glob pattern to auto-deny
/dirs remove allow <pattern>            Remove from allowlist
/dirs remove deny <pattern>             Remove from denylist
/dirs help                              Show help

# Changes are written to ~/.config/codemason/codemason.json and apply to all projects
```

Pattern matching uses glob syntax:
- `*` matches any sequence of characters (except `/`)
- `**` matches any sequence of characters (including `/`)
- `?` matches any single character
- `[abc]` matches any character in the set

### 13.3 `/yolo` — Toggle YOLO Mode

```
/yolo                                   Toggle YOLO mode on/off
```

Also toggled with `Alt+Y`. Persists to `codemason.json`.

### 13.4 `/autopilot` — Autonomous Operation

```
/autopilot on                           Enable autopilot
/autopilot on --max-tokens N            Enable with token budget
/autopilot on --max-time N              Enable with time budget (seconds)
/autopilot off                          Disable autopilot
/autopilot status                       Show current state
```

---

## 14. Worked Examples

These go in your global config, `~/.config/codemason/codemason.json`. A project config
cannot allow anything (see [section 2](#2-permission-rule-schema)). The general `**`
rule comes first in each category, because the last matching rule wins.

### 14.1 Safe Development Setup

Lets the agent work freely within `src/`, `tests/` and `docs/`, and run `cargo` and
`git`, but prompts for anything else:

```json
{
  "permission": [
    { "permission": "read", "pattern": "**", "action": "allow" },
    { "permission": "edit", "pattern": "**", "action": "ask" },
    { "permission": "edit", "pattern": "src/**", "action": "allow" },
    { "permission": "edit", "pattern": "tests/**", "action": "allow" },
    { "permission": "edit", "pattern": "docs/**", "action": "allow" },
    { "permission": "bash", "pattern": "**", "action": "ask" },
    { "permission": "bash", "pattern": "cargo", "action": "allow" },
    { "permission": "bash", "pattern": "git", "action": "allow" }
  ],
  "dirs": {
    "denylist": ["secrets/**", "*.env", ".ssh/**", ".aws/**"]
  }
}
```

### 14.2 CI/CD Agent with Network Access

An agent that can fetch from the web and run `git` and `cargo`, but cannot use the
edit tools outside the build output:

```json
{
  "permission": [
    { "permission": "read", "pattern": "**", "action": "allow" },
    { "permission": "edit", "pattern": "**", "action": "deny" },
    { "permission": "edit", "pattern": "target/**", "action": "allow" },
    { "permission": "web", "pattern": "**", "action": "allow" },
    { "permission": "bash", "pattern": "**", "action": "deny" },
    { "permission": "bash", "pattern": "git", "action": "allow" },
    { "permission": "bash", "pattern": "cargo", "action": "allow" }
  ],
  "bash": {
    "allowlist": ["curl"]
  }
}
```

### 14.3 Read-Only Code Reviewer

A session that reads and searches, with the edit tools, the web and most commands refused.
Commands made up only of programs on the [safe list](#5-the-7-layer-bash-security-model) still
run, `cp` and `mv` included. A `bash` deny rule under `agent.<name>.permission` refuses
them too. Many other tools ask, but some do not, such as `new_agent`; a sub-agent does not ask
before it uses tools that no rule denies, such as `git_commit`:

```json
{
  "permission": [
    { "permission": "read", "pattern": "**", "action": "allow" },
    { "permission": "edit", "pattern": "**", "action": "deny" },
    { "permission": "bash", "pattern": "**", "action": "deny" },
    { "permission": "web", "pattern": "**", "action": "deny" }
  ]
}
```

### 14.4 Fully Autonomous (YOLO + Autopilot)

For trusted local environments where you want the agent to work completely
unattended:

```bash
# Start with YOLO mode and auto-approve
codemason --yes

# In the GUI, enable autopilot with limits
/autopilot on --max-tokens 200000 --max-time 3600
```

Or configure in `codemason.json`:

```json
{
  "yolo": true
}
```

Then in the GUI:
```
/yolo
/autopilot on --max-time 1800
```

> **Warning:** YOLO mode bypasses all safety checks. Only use it in
> disposable environments (containers, VMs) or when you fully trust the
> agent and its inputs.

### 14.5 Selective Bash Access

Allow specific programs without prompting while keeping everything else
interactive. A rule cannot allow only `git status`, so this allows `git` and blocks
`git push` with the denylist, which refuses any command that contains that text:

```json
{
  "bash": {
    "allowlist": ["curl", "kubectl", "terraform"],
    "denylist": ["docker rm -f", "kubectl delete", "git push"]
  },
  "permission": [
    { "permission": "bash", "pattern": "**", "action": "ask" },
    { "permission": "bash", "pattern": "cargo", "action": "allow" },
    { "permission": "bash", "pattern": "git", "action": "allow" }
  ]
}
```

### 14.6 Denying Access to Secrets

Block access to credential files regardless of other rules:

```json
{
  "dirs": {
    "denylist": [
      "secrets/**",
      "*.env",
      ".env*",
      "**/.aws/**",
      "**/.ssh/**",
      "**/credentials*",
      "**/*.pem",
      "**/*.key"
    ]
  }
}
```

The denylist is checked before the permission ruleset, so these patterns
override any `allow` rules.

---

## See Also

| Document                          | Topic                                          |
|-----------------------------------|------------------------------------------------|
| `docs/howtos/tutorial.md`         | GUI walkthrough, keybindings, getting started  |
| `docs/howtos/tools/INDEX.md`      | Complete tool catalog with schemas (by category) |
| `docs/howtos/custom-agents.md`    | Custom agent definitions with permission rules |
| `docs/howtos/hooks.md`            | PreToolUse/PostToolUse lifecycle hooks          |
| `docs/howtos/llmsecurity.md`      | LLM security analyzer (tightening-only layer)  |
| `docs/howtos/codeindex.md`        | Code index tools (hardwired auto-approve)      |
| `docs/howtos/teams.md`            | Team coordination tools                        |
| `SPEC.md` (project root)          | Architecture spec, Section 4: Security & Permissions |
| `QUICKSTART.md` (project root)     | Quick start guide                              |
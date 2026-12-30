# Deny rules that hold: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `deny` rule refuses the call wherever it is written, and a read-only agent cannot write.

**Architecture:** `Config` remembers which general rules came from the project, and
`PermissionChecker` asks both groups and takes the stricter answer. `AgentInfo` carries the rules
of its agent file and a tool limit. The dispatch refuses by both at the place where
`agent.<name>.permission` is checked today (stage 8b), before any prompt or YOLO path.

**Tech Stack:** Rust 2024, `globset`, `cargo nextest`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-30-deny-rules-design.md`

## Global Constraints

- A project can tighten the user's rules, never loosen them.
- Rules of an agent, rules of an agent file and the tool limit also hold in YOLO mode and with
  `--yes`. General rules still give way to them, as documented.
- Each new test is seen to fail before the fix. No existing assertion is changed; if one
  contradicts the spec, stop and ask the owner.
- Tests go in `tests/`, are listed in `tests/all.rs`, write only below `target/temp/`, and pass on
  Windows. A test that sets an environment variable takes `crate::global_env_lock()`.
- `cargo fmt` after every `.rs` edit; clippy clean; no `unsafe`, no `.unwrap()` in production
  code; ASCII only; `///` on public items.
- `Config.permission` keeps its content and order: existing tests and other readers use it.

## Review Focus

- A user's `deny` followed by an `allow` exception in the same list: the exception still works
  when a project adds rules (Task 1).
- A tool called by an alias or in another case (`bash`, `write_file`): refused as its real name is
  (Task 4).
- A deferred tool: `tool_search`, `tool_info` and `load_tools` do not offer a tool that the agent
  may not use (Task 4).
- An edit of several files, one of them denied by the agent file: refused as a whole (Task 3).
- A chat switched to `/plan` and back: the limit goes with the agent and ends with it (Task 4).

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-config/src/config.rs` | `merge_project`: keep the user's agent denies, mark project rules, guard the default agent |
| `crates/codemason-config/src/permission.rs` | Two groups of rules, the stricter answer |
| `crates/codemason-agent/src/agent/mod.rs`, `agent/custom.rs` | The two new fields of `AgentInfo` and who sets them |
| `crates/codemason-agent/src/agent/tool_limit.rs` (new) | The lists of allowed tools |
| `crates/codemason-agent/src/session/{permissions,dispatch,processor,loop_steps}.rs`, `workflow/steps.rs`, `tool/{mod,tool_info,lazy_load}.rs` | Enforce and do not offer |
| `crates/codemason-app-core/src/app/{prompt,models,reverse}.rs` | Show the same tools; `/reverse` no longer claims it can write |

---

### Task 1: The user's rules and the project's rules

**Files:** modify `config.rs`, `permission.rs`, `src/main.rs:1006`; test
`crates/codemason-config/tests/test_project_rules.rs` (new).

**Interfaces, produces:**
- `Config`: private `#[serde(skip)] project_permission: std::ops::Range<usize>`, the part of
  `permission` that `merge_project` added. Clamped to the length when read.
- `PermissionChecker::from_config(config: &Config) -> Self`: the layered checker.
  `for_config` builds on it and adds its own lists. `PermissionChecker::new(rules)` is unchanged.
- `check` keeps its signature. "Always" grants first, as today; then the last match in the user's
  group and the last match in the project's group; the stricter of the two (`Deny` > `Ask` >
  `Allow`); a group without a match has no say; `Ask` if neither matches.

- [ ] **Step 1: Write the failing tests.** Configs are built with `Config::merge_project(user, project)`.

| Test | User | Project | Expected |
| --- | --- | --- | --- |
| `project_ask_does_not_replace_a_user_deny` | deny edit `**` | ask edit `**` | `Deny` for `file:write`, `a.rs` |
| `project_ask_tightens_a_user_allow` | allow bash `git` | ask bash `git` | `Ask` |
| `project_deny_tightens_a_user_allow` | allow edit `**` | deny edit `secrets/**` | `Deny` in `secrets/`, `Allow` outside |
| `a_users_exception_survives_project_rules` | deny edit `**`, allow edit `docs/**` | deny edit `x/**` | `Allow` for `docs/a.md`, `Deny` for `a.rs` |
| `no_rule_still_asks` | none | none | `Ask` |
| `project_entry_keeps_the_users_agent_denies` | `agent.reviewer`: deny edit `**` | `agent.reviewer`: `prompt`, allow edit `**` | the merged entry has the project's prompt, and the last rule is the user's deny |
| `project_entry_without_rules_keeps_the_users_rules` | `agent.reviewer`: allow read, deny bash | `agent.reviewer`: `model` only | the merged rules equal the user's |

- [ ] **Step 2: Run them:** `cargo nextest run -p codemason-config -E 'test(test_project_rules::)'`.
  Expected: the first and the last two rows fail; a missing `from_config` is written as a plain
  `Self::new(config.permission.clone())` first, so that the failures are of behaviour.
- [ ] **Step 3: Implement.** In `merge_project`, before `merge_inner`: for each `overlay.agent`
  entry that `base.agent` has too, append the user's `Deny` rules, or take all the user's rules if
  the project's entry has none. Correct the doc comment of `merge_project`, which says a project
  cannot override a `deny`.
- [ ] **Step 4: Use `from_config` in `src/main.rs`.** Then run all of `codemason-config` and
  `cargo nextest run -p codemason-agent -E 'test(test_job_rules::) + test(dry_run)'`. Expected: pass.
- [ ] **Step 5: Commit** `fix(config): a project cannot loosen the user's deny rules`.

### Task 2: The default agent

**Files:** modify `config.rs` (`merge_project`); test `test_project_rules.rs`.

- [ ] **Step 1: Write the failing tests.**

| Test | User | Project | `default_agent` after the merge |
| --- | --- | --- | --- |
| `project_cannot_replace_a_chosen_default_agent` | `"default_agent": "reviewer"` | `"build"` | `reviewer` |
| `project_cannot_leave_a_default_agent_with_denies` | `agent.general`: deny bash `git` | `"build"` | `general` |
| `project_may_set_the_default_agent_otherwise` | `"default_agent": "general"`, no rules | `"build"` | `build` |

- [ ] **Step 2: Run them.** Expected: the first two fail, the third passes.
- [ ] **Step 3: Implement.** Set `overlay.specified_default_agent = false` and push
  `"default_agent"` to `rejected`, if the names differ and either `base.default_agent` is not
  `default_agent_name()` or its entry in `base.agent` has a `Deny` rule.
- [ ] **Step 4: Run all of `codemason-config`.** Expected: pass, `test_config_load_for` included.
- [ ] **Step 5: Commit** `fix(config): a project cannot replace a default agent that has deny rules`.

### Task 3: Rules in agent files

**Files:** modify `agent/mod.rs`, `agent/custom.rs`, `session/permissions.rs`, `dispatch.rs`,
`processor.rs:8356`, `workflow/steps.rs:367`; test
`crates/codemason-agent/tests/test_agent_file_rules.rs` (new).

**Interfaces, produces:**
- `AgentInfo.file_rules: Vec<PermissionRuleset>` with `#[serde(default)]`: one ruleset per agent
  file of this name. Empty for built-in agents and for agents that exist only in the config.
- `session::permissions::AgentRules`, with `for_agent(config: &Config, agent: &AgentInfo) ->
  Option<Self>` and `deny(&self, permission: &str, tool_name: &str, input: &Value) -> bool`. It
  asks the existing `agent_deny_checker` for the config, and one `PermissionChecker` per file with
  all its rules, each through `agent_rules_deny`. Any refusal refuses.
- `ToolDispatchContext.agent_deny_rules` becomes `Option<Arc<AgentRules>>`.

- [ ] **Step 1: Write the failing tests.** The first five go through `process_message` with a
  scripted model, as `test_unified_dispatch.rs` does; the agent comes from
  `resolve_agent_with_customs` and a file in a scratch project. Each asserts that the call's part
  is an error and that the target file is unchanged.

| Test | Rules of the file | Call | Expected |
| --- | --- | --- | --- |
| `a_file_deny_refuses_an_edit` | deny edit `**` | `Write a.txt` | refused, no prompt |
| `a_file_deny_holds_with_auto_approve` | deny edit `**` | the same, `auto_approve = true` | refused |
| `a_later_allow_makes_an_exception` | deny edit `**`, allow edit `docs/**` | `Write docs/a.md`, `Write a.txt` | the first runs, the second is refused |
| `a_file_allow_grants_nothing` | allow edit `**` | `Write a.txt` in a chat whose answer is no | asked, then refused |
| `one_denied_file_refuses_a_multi_edit` | deny edit `secrets/**` | `multi_edit` of `a.txt` and `secrets/b.txt` | refused, both unchanged |
| `the_users_file_still_counts_under_a_project_file` | the user's file: deny bash `**`; the project's of the same name: none | `AgentRules::deny` for `Bash` | `true`; the project's prompt is used |
| `a_custom_leader_cannot_edit` | `role: team-leader`, no rules | `AgentRules::deny` for `Edit` | `true` |
| `a_command_step_obeys_the_file_of_the_default_agent` | deny bash `git` | command step `git status` | fails, names the agent file |

- [ ] **Step 2: Run them:** `cargo nextest run -p codemason-agent -E 'test(test_agent_file_rules::)'`.
  Expected: all fail but `a_file_allow_grants_nothing`.
- [ ] **Step 3: Implement.** In `scan_file`, a definition that loses to another of the same name
  leaves its rules in `file_rules` of the winner, whichever of the two wins. Leave the order of
  precedence as it is. The refusal reads `Permission denied by the rules of agent '<name>' (its
  agent file or agent.<name>.permission) for <tool>`; keep the words that existing tests check.
- [ ] **Step 4: Run** the new tests, `test(test_agent_permission_deny::)`,
  `test(test_agent_team_leader::)`, `test(test_workflow_steps::)` and `test(custom)`. Expected: pass.
- [ ] **Step 5: Commit** `fix(agent): deny rules in an agent file refuse the call`.

### Task 4: The read-only built-in agents

**Files:** create `agent/tool_limit.rs`; modify `agent/mod.rs`, `dispatch.rs`, `processor.rs`,
`loop_steps.rs`, `tool/mod.rs`, `tool/tool_info.rs`, `tool/lazy_load.rs`, and in
`codemason-app-core` `prompt.rs`, `models.rs`, `reverse.rs`; test
`crates/codemason-agent/tests/test_read_only_agents.rs` (new).

**Interfaces, produces:**
- `enum ToolLimit { None, ReadOnly, TeamLeader }` (`Default` = `None`, serde), and
  `ToolLimit::allows(self, tool_name: &str) -> bool`, which ignores ASCII case.
- `AgentInfo.tool_limit: ToolLimit` with `#[serde(default)]`. `ReadOnly` for `ask`, `plan`,
  `explore`, `security-auditor`; `TeamLeader` for `team-leader`; `None` for all others, custom
  agents included. No config entry can change it.
- `filter_limited_tools(defs, limit, alias_table)` in `tool/mod.rs`, a sibling of
  `filter_editor_tools`, used at each place where that one is used.

The list of `ReadOnly`:

| Group | Tools |
| --- | --- |
| Files | `read`, `list`, `Glob`, `Grep`, `file_info`, `diff_files`, `pdf_read`, `get_env` |
| Code index | every tool of category `codeindex:read`, by name, and `codeindex_reindex` |
| Git and forges | every tool of category `git:read`, `github:read`, `gitlab:read`, by name |
| Web | `webfetch`, `websearch`, `mf_fetch`, `mf_search`, `mf_crawl`; `mf_screenshot` only if it writes no file |
| Own data | `memory_recall`, `conversation_search`, `session_search`, `spec_list`, `spec_read`, `spec_search`, `spec_coverage`, `scheduled_list`, `autofix_status` |
| Control | `think`, `agent_complete`, `load_tools`, `tool_search`, `tool_info`, `commands_info`, `codemason_info`, `model_info`, `os_info`, `mf_version`, `calculator`, `DateTime`, `AskUserQuestion`, `EnterPlanMode`, `ExitPlanMode`, `TaskCreate`, `TaskGet`, `TaskList`, `TaskUpdate` |
| Member of a team | `team_status`, `team_task_list`, `team_task_claim`, `team_task_complete`, `team_message`, `team_broadcast`, `team_read_messages`, `team_memory_read`, `team_idle`, `team_submit_plan`, `team_shutdown_ack` |

`TeamLeader` adds every tool of category `team:manage`, by name, `team_wait`, `list_agents`,
`wait_agents` and `cancel_agent`. `new_agent` stays out.

- [ ] **Step 1: Write the failing tests.**

| Test | What it proves |
| --- | --- |
| `each_limited_agent_is_refused_a_write` | for each of the five, a scripted `Write` and a scripted `Bash` through `process_message` with `auto_approve = true` are refused, and the file is not there |
| `an_alias_does_not_get_around_the_limit` | the same for `explore` with `bash` and one alias of `Write` from the alias table |
| `a_limited_agent_can_still_read` | `explore` runs `read` on a file of the project |
| `the_model_is_offered_only_allowed_tools` | the tools of the captured request for `explore` all pass `ToolLimit::ReadOnly.allows`, and `Bash` is not among them |
| `deferred_tools_are_not_offered` | `load_tools`, `tool_search` and `tool_info` for `explore` do not give `git_commit` |
| `settings_cannot_lift_the_limit` | `agent.explore.permission` with allow bash `**` and allow edit `**` changes nothing |
| `an_mcp_tool_is_refused` | a registered tool of category `mcp` is refused for `explore` |
| `every_allowed_tool_only_reads` | each name on the lists is registered in the default registry, and its category is in `READ_ONLY_PERMISSION_CATEGORIES` or its name is in a list of exceptions that the test spells out |
| `other_agents_have_no_limit` | `general`, `build` and a custom agent have `ToolLimit::None` |

- [ ] **Step 2: Run them:** `cargo nextest run -p codemason-agent -E 'test(test_read_only_agents::)'`.
  Expected: the refusal and offer tests fail; `a_limited_agent_can_still_read` and
  `other_agents_have_no_limit` pass.
- [ ] **Step 3: Implement.** The dispatch check comes right before stage 8b and judges the
  resolved name of the tool. The refusal reads `'<tool>' is not available to the agent '<name>',
  which only reads. Report what you found, or say what should be changed`. In `reverse.rs`, delete
  the line that gives `explore` the default permissions; correct the prompt of `ask` only if a test
  shows it is needed.
- [ ] **Step 4: Check `/plan`.** One test in `codemason-app-core`: after
  `execute_plan_delegation` the session's agent has `ToolLimit::ReadOnly`, and after the way back
  it has the limit of the agent before.
- [ ] **Step 5: Run** all of `codemason-agent`, and in `codemason-app-core`
  `test(prompt) + test(reverse) + test(plan) + test(agent)`. Expected: pass.
- [ ] **Step 6: Commit** `fix(agent): the read-only agents can only read`.

### Task 5: Documents and the complete check

**Files:** `docs/howtos/permissions.md` (lines 100 to 116, 714 to 726, 800 to 840),
`docs/howtos/custom-agents.md` (Permission Rules, the table of built-in agents, the examples),
`docs/howtos/WORKFLOWS.md` (lines 117, 439, 732, 790, 871; the webhook example keeps only the
rules it still needs), `SPEC.md` (lines 963, 1777, 8912 and the config section), `QUICKSTART.md`
(agent table), `CHANGELOG.md`, and the comments the spec's scope names: `permissions.rs` module
top, `agent_deny_checker`, `subagent_yolo_bypasses_prompt`, `AgentConfig.permission`,
`ToolDispatchContext.write_capable_tools`.

- [ ] **Step 1: Correct the documents.** The changelog says under "Fixed" what now holds, and under
  "Changed" that agent files with `deny` rules start to refuse, and that the five agents lose the
  shell, skills, MCP tools and starting other agents.
- [ ] **Step 2: Check the documents:** `python3 scripts/check-doc-links.py`. Expected: `doc links ok`.
- [ ] **Step 3: Run the complete check:** `cargo fmt --check`, clippy with CI's flags, the
  dead-code lint, rustdoc with `-D warnings`, every `scripts/check-*`, and
  `cargo nextest run --workspace --no-fail-fast` once, into a file. Expected: no failure.
- [ ] **Step 4: Commit** `docs: deny rules that hold`.

## Known limits, to report and not to fix here

- Agent files are read again only when their folder changes. A rule edited in place counts after a
  restart.
- An agent file that cannot be loaded is skipped with a message in the log, with its rules.

# Deny rules that hold: design

Date: 2026-12-30. Status: approved 2026-12-30. Branch: `claude/deny-rules`.

## Why

A `deny` rule is a promise: the call is refused. Today four gaps break that promise. They were
found by reading the code; none is reproduced yet. Each gets a failing test before its fix.

| Gap | What happens today | Where |
| --- | --- | --- |
| 1 | A project's `agent.<name>` entry replaces the user's, deny rules included. A project's general `ask` after a user's `deny` wins, and a sub-agent treats `ask` as yes | `Config::merge_project`, `merge_keyed` (`codemason-config/src/config.rs`) |
| 2 | A project's `default_agent` moves the user to an agent that the user's rules do not cover | `merge_inner`, same file |
| 3 | `permissions` in an agent file only shape the prompt | `agent_deny_checker` (`codemason-agent/src/session/permissions.rs`) reads the config only |
| 4 | The built-in agents `explore`, `plan`, `ask`, `security-auditor` and `team-leader` can edit files and run commands. The first two and the leader do so without a question | `read_only_permissions`, `team_leader_permissions` (`codemason-agent/src/agent/mod.rs`): never enforced |

## Goals

- A project can tighten the user's rules, never loosen them.
- A `deny` in an agent file refuses the call.
- An agent that is described as read-only cannot change anything.
- All of this also holds in YOLO mode and with `--yes`, except general rules, see "Not included".

## Approaches

The owner chose the scope, B of three:

| Choice | Gaps | Outcome |
| --- | --- | --- |
| A | 1 to 3, and `explore` | Smallest. Chosen first, then replaced by B |
| **B** | 1 to 4 | **Chosen** |
| C | 1 to 4, and agent jobs that take the rules of the wrong project | Later, a pull request of its own |

For gap 4 there were two ways: a list of forbidden tools, or a list of allowed ones. The list of
allowed tools is used, because a new tool then stays blocked until someone adds it.

## Design

### 1. The user's rules and the project's rules

- **Rules of an agent:** the project's `agent.<name>` entry still replaces the user's model,
  prompt and other settings. The user's `deny` rules for that agent are kept and added to it.
- **General rules:** the user's list and the project's list are checked separately. In each, the
  last match wins, as today. The stricter answer counts: `deny`, then `ask`, then `allow`. A list
  without a matching rule has no say; if neither matches, the answer is `ask`, as today.
- A project's `allow` rules are dropped, as today. "Always" answers work as today.
- The same check applies to chats, sub-agents, the dry run and jobs that run a workflow.

### 2. The default agent

A project's `default_agent` is ignored, with a warning in the log, if one of these is true:

- the default agent of the user's own config is another one than `general`. The name `general`
  alone does not count as a choice, because codemason writes it in every new config file;
- the user's config has `deny` rules for the default agent in force.

The first condition covers a default agent whose `deny` rules are in an agent file: such an agent
never has the bare name `general`.

### 3. Agent files

- The `permissions` of an agent file are enforced where `agent.<name>.permission` is: before any
  prompt, YOLO or `--yes`. The last match in the file wins, so `deny edit **` followed by
  `allow edit docs/**` refuses every edit outside `docs/`.
- `allow` and `ask` in a file never grant anything. They only make an exception to a `deny` in the
  same file.
- The rules of the config and of the file both count; either can refuse.
- If a project has an agent file with the same name as one of the user's, the `deny` rules of the
  user's file count too.
- A file with `role: team-leader` follows the leader's rules plus its own, as documented today.
  Those rules are now enforced.

### 4. The read-only built-in agents

These five agents get a fixed list of tool names. A tool outside it is not offered to the model,
and a call to it is refused before any prompt, YOLO or `--yes`.

| Allowed for all five | Tools |
| --- | --- |
| Read files and code | read, search and list tools, `pdf_read`, `diff_files`, the `codeindex_*` tools |
| Read history and forges | the reading `git_*`, `github_*` and `gitlab_*` tools |
| Read the web | the `web` tools, without `http_request`, which can send data |
| Read codemason's own data | memory, sessions, specs and schedule, without the writing tools |
| Work as an agent | `think`, `agent_complete`, `load_tools`, the information tools, the `Task*` list, questions to the user, plan mode, and the messages and tasks of a team it is a member of |

- **`team-leader` also gets** the tools that create and run a team, and those that wait for, list
  and cancel agents.
- **Not allowed for any of them:** `Bash`, `run_code`, every tool that writes a file, `git_*`
  tools that write, `http_request`, `open`, `Skill`, `new_agent`, new or changed jobs, and every
  tool of an MCP server or plugin. `Skill` and `new_agent` are out because the agent they start
  could write.
- Settings cannot lift this list. Someone who wants an `explore` with a shell makes an agent file.
- `build` and the coding agents do not change.
- A command step of a workflow is written by a person, so the list does not apply to it. The
  `deny` rules of the default agent do, those of its agent file included.

## What the user notices

- `explore` and `plan` no longer run commands, use skills or use MCP tools.
- `/plan` in a chat cannot edit.
- Agent files with `deny` rules start to refuse calls. The changelog says so under "Changed".
- A project's default agent has no effect for a user whose own is another one than `general`.

## Not included

- Jobs that run an agent and take the rules of the folder codemason was started in (choice C).
- General `deny` rules still give way to YOLO and `--yes`, as documented.
- A sub-agent still treats `ask` as yes when no `deny` applies. That is documented behaviour.
- The rules of `agent.<name>` do not follow to another agent that the model starts.

## Tests

- One failing test per gap and per rule above, then the fix. They go in `codemason-config` and
  `codemason-agent`, and are run through the real dispatch, not only the rule check.
- A test goes through every registered tool: each one that a read-only agent may use is either in
  a read-only category or in a short, named list of exceptions.
- Existing assertions stay as they are. If one contradicts this design, the owner is asked.

## Documents

`docs/howtos/permissions.md`, `docs/howtos/custom-agents.md`, `docs/howtos/WORKFLOWS.md`,
`SPEC.md`, `CHANGELOG.md`, and the code comments that describe the old
behaviour.

## Left to the builder

How the two general lists are kept in `Config` and `PermissionChecker`, the exact tool names of
each list, and the wording of the refusals. A refusal names the agent and what to do instead.

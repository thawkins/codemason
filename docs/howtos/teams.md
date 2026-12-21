# Teams How-To Manual

This guide is a practical, end-to-end manual for using the Teams capability in `codemason`.

It covers:

- Team concepts and data layout
- Blueprints — pre-built team templates
- GUI command workflows
- Tool-driven workflows
- Work context delegation
- Example operating patterns
- Configuration and file examples
- Troubleshooting and safe cleanup

---

## 1) What Teams are for

Teams let one lead session coordinate multiple teammate agents with:

- Shared task queue (`tasks.json`)
- Per-member mailbox messaging
- Persistent team configuration (`config.json`)
- Blueprint-based team templates with auto-spawning
- Work context propagation — teammates know exactly what code to target

Use Teams when you want parallel execution (for example: API/UI/tests split, or security/perf/test review swarms) while keeping one lead in control.

---

## 2) Team architecture and storage

Teams are persisted on disk:

- Project-local (preferred): `[PROJECT]/.codemason/teams/<team-name>/`
- Global fallback: `~/.codemason/teams/<team-name>/`

Typical structure:

```text
.codemason/
  teams/
    feature-squad/
      config.json
      tasks.json
      README.md
      mailbox/
        tm-001.ndjson
        tm-002.ndjson
```

Key files:

- `config.json`: team metadata, members, settings, lifecycle state
- `tasks.json`: shared task list and status
- `README.md`: team documentation (copied from blueprint if used)
- `mailbox/*.ndjson`: teammate/lead messages

---

## 3) Blueprints

Blueprints are pre-built team templates that define which teammates to spawn and what seed tasks to create. When you create a team with a blueprint, all teammates are spawned automatically with their role-specific prompts.

### Blueprint storage locations

Blueprints are searched in priority order (closest wins):

1. **Project-local:** `[PROJECT]/.codemason/blueprints/teams/<name>/`
2. **User-config (XDG):** `~/.config/codemason/blueprints/teams/<name>/`
3. **User-global (legacy):** `~/.codemason/blueprints/teams/<name>/`

### Blueprint directory structure

```text
.codemason/blueprints/teams/code-review/
  README.md              # Team description (copied to team directory)
  spawn-prompts.json     # Teammate definitions with role-specific prompts
  task-seed.json         # Initial tasks seeded on team creation
```

### spawn-prompts.json format

Defines teammates to auto-spawn when the team is created:

```json
[
  {
    "tool_name": "team_spawn",
    "teammate_name": "security-reviewer",
    "agent_type": "general",
    "prompt": "Perform a focused security review of the codebase..."
  },
  {
    "tool_name": "team_spawn",
    "teammate_name": "test-reviewer",
    "agent_type": "general",
    "prompt": "Review test coverage and identify gaps..."
  }
]
```

### task-seed.json format

Defines initial tasks created when the team is set up:

```json
[
  {
    "tool": "team_task_create",
    "input": {
      "title": "Audit authentication boundaries",
      "description": "Confirm session/auth checks protect privileged actions."
    }
  }
]
```

Both `"input"` and `"args"` keys are supported for tool arguments.

### Browsing installed blueprints

Use the `/team blueprint` slash command:

```text
/team blueprint              # List all installed blueprints
/team blueprint code-review  # Show detailed summary of a specific blueprint
```

The list view shows a table with blueprint name, scope (project/global), teammate count, task count, and description. The detail view shows the full README, teammate table (name, type, prompt), seed tasks table (title, description), and usage instructions.

---

## 4) Quick start in the GUI

### Create a team from a blueprint (recommended)

```text
/team create code-review
```

This launches a `team-leader` sub-agent in the background, creates a team led by that
leader using the `code-review` blueprint, auto-spawns all defined teammates with their
prompts, and seeds the initial task list. The blueprint parameter is required; an optional
name and free-text context may follow (`/team create code-review my-review Focus on src/auth`).
Your own session is never the team's lead: the leader runs `team_wait`, follows up on stuck
work and reports a summary back to your session when the team is done.

When the LLM wants a team it spawns a leader with
`new_agent agent="team-leader" background=true task="Use blueprint code-review. Context: ..."`
and waits for it with `wait_agents`. The task should **always carry the context** — which
files/directories to review, what to produce, and where to write output. The leader passes
it to `team_create`, which prepends it to every teammate's spawn prompt.

### Wait for teammates to finish

The leader calls `team_wait` to block until all teammates complete their initial work. The
session that spawned the leader waits for the leader with `wait_agents`; `wait_agents` only
tracks `new_agent` sub-agents (leaders included), never teammates directly.

### Inspect team state

```text
/team                 # Same as /team status
/team status          # Show active team with member table
/team tasks           # Show shared task list
/team show            # List all registered teams
/team show myteam     # Show details for a specific team
```

### View teammate output

In the Sessions pane, click a teammate's row to open its session. This shows all tool calls, results, and messages in the same rich format as the primary Messages panel — including inline diffs, result summaries, and reasoning blocks.

### Message teammates

```text
/team message api-builder Please prioritize auth error handling.
```

### End-of-work actions

```text
/team clear                 # clear shared tasks list only
/team close                 # close active team in this session only
/team delete feature-squad  # delete persisted team from disk
/team cleanup               # cleanup active team (conservative guardrails)
```

### Sweeping what nothing is using (GUI)

**Agent > Cleanup** (the **Maintenance** group at the end of the **Agent** ribbon
tab) opens a dialog over every unused session worktree of your projects plus the
swarm and team folders no live team manager drives and no open session is using.
Each entry is a checkbox, and only the ticked ones are deleted.

It applies the same guards `/team cleanup` and `/team delete` do, at the moment
of removal rather than from a cached view: a team folder whose on-disk roster
still has a live or shutting-down teammate is kept and named, a worktree with
uncommitted changes is refused (never `--force`), and a folder that became busy
after the list was drawn is re-checked and kept with its reason. The `Disbanded`
write happens inside the team store's exclusive lock, which is also what stops a
leader spawning a teammate into a folder that is about to go. Anything the scan
could not read - the project list, one project's worktrees, a project's team
root - is drawn under a `SCAN_INCOMPLETE` heading instead of `Nothing unused`, so
an empty list is never mistaken for a clean tree.

---

## 5) Complete slash command reference

The full `/team` syntax and subcommand table (`help`, `status`, `show`,
`create`, `close`, `delete`, `blueprint`, `message`, `tasks`, `clear`,
`cleanup`, `forcecleanup`, `focus`) is in
[slashcommands/team.md](slashcommands/team.md#options--subcommands).

Alias: `/teams ...` routes to `/team ...` (for example `/teams help`, `/teams blueprint`).

---

## 6) Tool-based workflow (leader + teammates)

Teams are fully operable via tools. GUI commands are convenience wrappers.

Only a `team-leader` agent may call `team_create`; any other session gets a refusal naming
`new_agent agent="team-leader"` as the replacement. The primary agent spawns a leader:

```json
{
  "tool": "new_agent",
  "input": {
    "agent": "team-leader",
    "background": true,
    "task": "Use blueprint code-review. Context: Review crates/codemason-server for security issues. Write findings to crates/codemason-server/COMPLIANCE.md"
  }
}
```

and then calls `wait_agents`. The rest of this section is what the leader does.

### 6.1 Create team with context

```json
{
  "tool": "team_create",
  "input": {
    "blueprint": "code-review",
    "context": "Review the crates/codemason-server directory for security issues, test coverage gaps, and performance problems. Write findings to crates/codemason-server/COMPLIANCE.md",
    "project_local": true
  }
}
```

The `context` parameter is critical — it tells every auto-spawned teammate **exactly what code** to target. Without it, teammates only receive their generic role prompt from the blueprint.

If the team already exists, `team_create` gracefully recovers and re-applies the blueprint.

The GUI's `/team create` first refuses a blueprint that is not installed, before anything
is created. It then launches the team leader (`launch_leader_for_team_with_seed`): the team
is created with the leader's session as lead, and the blueprint is seeded with
`seed_only: true` as the leader's session, all before the leader's first step, so the
leader's first `team_wait` already sees its teammates. A seeding error fails the launch:
the team and the leader session are removed and no leader task is left. With `seed_only`,
any refused or failed seed entry (for example a `team_spawn` the session's permissions do
not allow: add an allow rule for `team:manage`), or a `spawn-prompts.json` that spawns
nobody, is such an error, and the status names each refused tool and its permission. `seed_only`
applies the blueprint to the existing team and never creates (or re-creates) its
directory, and it is accepted only from the team's lead session. The leader is told the
team already exists, so it skips `team_create`, goes straight to `team_wait`, and calls
`team_cleanup` once it has its summary. `/team close`, `/team delete` and
`/team forcecleanup` cancel the team's running leader. The leader's `team_cleanup` reports
the leader's own session; the session that launched the leader still clears the team from
its Sessions pane rows and its swarm state.

### 6.2 Wait for teammates

After `team_create` spawns all teammates, call `team_wait` immediately:

```json
{
  "tool": "team_wait",
  "input": {
    "team_name": "code-review-20260329-13-10-25",
    "timeout_secs": 300
  }
}
```

This blocks until all teammates become idle. **Do NOT use `wait_agents`** — that only tracks `new_agent` sub-agents, not team members.

### 6.3 Spawn additional teammates (manual)

```json
{
  "tool": "team_spawn",
  "input": {
    "team_name": "feature-squad",
    "teammate_name": "api-builder",
    "agent_type": "general",
    "prompt": "Implement backend endpoint + validation for the feature."
  }
}
```

Note: When using blueprints, teammates are spawned automatically — do NOT re-spawn them manually.

### 6.4 Create tasks

```json
{
  "tool": "team_task_create",
  "input": {
    "team_name": "feature-squad",
    "title": "Implement API endpoints",
    "description": "Create API routes and data access for feature flow.",
    "depends_on": []
  }
}
```

### 6.5 Claim and complete tasks (teammate sessions)

- Claim next available task: `team_task_claim`
- Complete claimed task: `team_task_complete` — accepted only from the task's
  assigned agent or the lead. A refusal does not hand the task over; it reports
  `rejection_reason` (`not_owner`, `not_claimed`, `already_completed`) plus the
  current owner, and leaves the task list untouched.
- Lead withdraws work: `team_task_cancel` (lead-only). Only `pending` and
  `in_progress` tasks are cancellable; the owner is notified through its
  mailbox; the task stays in the list with status `cancelled` rather than being
  deleted, so the team records that the work was dropped rather than done.

### 6.6 Check status and communicate

- `team_status` — Full team report: member states, task summary, each member's
  last five status transitions (from `status-history.jsonl`), `Undelivered
  messages` stranded in a terminated teammate's mailbox, `Plans awaiting a
  verdict`, and `Hook failures` for quality gates that could not run
- `team_task_list` — List all tasks with status
- `team_message` — Send direct message to a teammate
- `team_read_messages` — Read inbox messages
- `team_broadcast` — Send message to all teammates
- `team_assign_task` — Lead assigns a specific task to a teammate
- `team_idle` — Teammate signals it has no more work
- `team_cleanup` — Lead tears the team down after all teammates have stopped.
  Refused while any member is live or shutting down; parked (`idle`,
  `plan_pending`, `blocked`, `suspended`) and terminal members never block.
  `force: true` is the only override, and `/team cleanup` and `/team delete`
  share the same guard.

### 6.6.1 State machines the runtime enforces

Three rules are enforced rather than merely documented, and each refusal is
visible in the tool result and the event stream:

- **One member-status writer.** `TeamManager::set_member_status` validates the
  move against the transition table, applies the destination status's side
  effects, persists the roster once, appends one record to
  `status-history.jsonl`, and publishes exactly one `TeammateStatusChanged`.
  `MemberStatus::is_terminal` / `is_parked` / `is_live` are the predicates every
  guard uses, so time a parked member spends waiting is never evidence of a
  wedge.
- **One task-status transition table.** `TaskStatus::can_transition_to` and
  `transition_task` are the single writer of `Task::status`, so the claim and
  completion paths cannot disagree about which moves are possible. Every
  `tasks.json` write runs `TaskList::validate()` first and refuses a duplicate
  id, a dangling `depends_on` edge, or a dependency cycle, naming the offending
  task and chain.
- **Hook failures are recorded.** A quality-gate hook that cannot run (invalid
  command, spawn failure, 30-second timeout) appends a record to
  `hook-failures.jsonl` and its count surfaces in `team_status`, so an inert
  hook is never mistaken for one that ran and approved.

### 6.6.2 Who is calling, and where the runtime lives

**Every team tool except `team_create` resolves its caller first**
(`tool::team_caller`). It uses the session's team context when that names the
team; otherwise it falls back to the team's `config.json`, where the caller is
the lead if the session is `lead_session_id` and a teammate if it is a member's
`session_id`. A session that is neither is refused.

Lead-only tools refuse a teammate: `team_spawn`, `team_task_create`,
`team_assign_task`, `team_approve_plan`, `team_shutdown_teammate`,
`team_cleanup` and `team_wait`. Before this check landed a teammate could
approve its own plan or force-delete the whole team, and a session outside the
team could read another team's mailbox. `team_wait` without `team_name` defaults
to the caller's own team.

**The team runtime is bound before tool dispatch, in every entry point.** Only
the GUI ever created a `TeamManager`, so in `codemason run`, `codemason serve` and ACP
mode `team_spawn` reported a teammate as "queued" but never started it. The
session processor now binds the runtime for the team its session leads
(`SessionProcessor::ensure_team_manager`), reconciles members queued in
`Spawning`, and starts the watchdog. A `team_spawn` that runs before the runtime
exists (the same step as `team_create`) returns an error telling you to call it
again, instead of a false "queued".

**One runtime per team.** The processor keeps a per-team registry of runtimes
(`TeamManagers`, keyed by team name), so several teams - one per team leader,
plus `/swarm` - run side by side on one processor:

- binding one team's manager never evicts or reads another team's;
- `bind` refuses a second live manager for the same team, so one bound meanwhile
  wins and the newcomer is dropped unused;
- a manager whose team is gone (closed, deleted, cleaned up) is unbound by
  `prune_stale`, and `remove_if` unbinds a manager only if it is still the one
  bound, so a manager another session bound meanwhile is kept;
- `launch_leader_for_team` binds the new team's manager (named for the leader's
  session) as soon as the team exists, so `/team create` seeding and `/swarm`
  can spawn teammates immediately; a leader that creates its own team through
  `team_create` gets its manager bound at the start of its next step;
- `spawn_teammate` refuses a `team_name` its manager does not drive;
- `team_shutdown_teammate` and `team_task_cancel` use the bound manager only
  when it drives the named team, and otherwise act on disk.

**Roster writes are atomic.** Every read-modify-write of `config.json` goes
through `TeamStore::update`, which holds the exclusive lock from read to write
and skips the write when nothing changed. Two teammates changing status at once
can no longer read the same snapshot and silently discard one change.

### 6.7 Plan approval (optional)

When `settings.require_plan_approval` is `true` in the team config,
teammates must get sign-off before mutating work:

1. Teammate calls `team_submit_plan` with its plan.
2. The lead reviews and calls `team_approve_plan` (accept or reject).
   Member state tracks `plan_status` / `plan_request_id` for correlation.

### 6.8 Team memory

Teammates can persist shared notes via `team_memory_read` /
`team_memory_write`, backed by the SQLite memory store (default bucket
`MEMORY.md`). Access is gated by the member's `memory` scope
(`"user"` or `"project"` in the member profile); members with
`"none"` cannot use team memory.

### 6.9 Per-teammate model override

Team members accept a `model_override` field (and `team_spawn` a matching
parameter) to pin a teammate to a specific `provider:model` instead of the
globally selected model.

### 6.10 Team hooks

`TeamSettings.hooks` accepts hook entries (`HookEvent` + command) that the
runtime executes via `run_team_hook` at team lifecycle events — the same
`HookEntry` format as global session hooks.

A `TeammateIdle` hook reads a JSON object on stdin with `team_name`, `agent_id`
and `summary`. `gave_up_reason` is present only when the teammate is giving up
its in-progress task, so a quality gate can let it stop instead of sending it
back to work.

---

## 7) Work context delegation

When a team is created and assigned work, the specific details about what code needs to be addressed must flow through to every teammate. This is handled by the `context` parameter on `team_create`.

### How context flows

1. User asks: *"Review the crates/codemason-server directory for security issues"*
2. Lead calls `team_create` with `context: "Review the crates/codemason-server directory..."`
3. Each teammate's spawn prompt from the blueprint gets the context prepended:

```text
## Work Context
Review the crates/codemason-server directory for security issues, test coverage,
and performance problems. Write findings to COMPLIANCE.md.

## Your Role
Perform a focused security review of the assigned code...
```

4. Teammates immediately know which files to read and what to produce.

### Best practices for context

- Include **specific directories/files** to target
- Specify **output format** (e.g., "write to COMPLIANCE.md")
- Mention **what to look for** (security, performance, tests)
- Keep it concise but complete — this is the teammates' primary instruction

---

## 8) Teams in the Sessions pane (GUI)

There is no separate Teams pane: a team's leader and teammates are listed in
the Sessions pane under the session that started the team.

```text
    Fix auth flow
      v team-leader: code-review  review the PR          [||] [trash]
          security-reviewer  check the auth code          [||] [trash]
          test-reviewer (plan)  cover the parser          [||] [trash]
          performance-reviewer (paused)  profile it       [>]  [trash]
```

- The leader row reads `team-leader: <team>` with the first line of its
  task; its triangle hides or shows the teammates. A stopped leader is
  greyed with `(stopped)`, a finished one with `(done)`.
- A teammate row shows the agent icon, its name (with `(plan)`, `(paused)`
  or `(blocked)`) and the first line of its work. A teammate that has not
  started is a dimmed placeholder.
- Click a row to open that agent's session and watch its full output (tool
  calls, results, messages); a prompt typed there goes to that agent.
- Each row ends in a run/pause toggle and a trash can, both asking first.
  On the leader they cascade: Pause/Run reach every teammate, and Delete
  cancels the leader, shuts the teammates down and deletes the team. On a
  teammate, Delete shuts it down and removes it from the team.
- Right-click a teammate whose plan waits for approval for `Approve plan`
  and `Reject plan` (the `/team approve` / `/team reject` verdict; a
  rejection from the menu asks the teammate to revise and resubmit).
- Hover a row for its status: agent type, status (a blocked teammate names
  what it waits for), model or `(inherited)`, elapsed time, steps, tasks
  claimed and done, and messages sent and received.

## 9) Example operation playbooks

### 9.1 Blueprint-based code review (recommended)

1. Browse available blueprints:

```text
/team blueprint
```

2. Inspect the code-review blueprint:

```text
/team blueprint code-review
```

3. Ask codemason to create and run the team:

```text
Create a code-review team and have it review the crates/codemason-server directory
for security issues, test gaps, and performance problems. Write the output to
COMPLIANCE.md in the crates/codemason-server folder.
```

The LLM will:
- Call `team_create` with `blueprint="code-review"` and `context="Review the crates/codemason-server directory..."`
- All 3 teammates auto-spawn with the context prepended to their prompts
- Call `team_wait` to block until all teammates finish
- Call `team_status` to collect findings
- Aggregate results into the requested output file

### 9.2 Parallel feature delivery (API/UI/Tests)

1. Lead creates team:

```text
/team create parallel-feature
```

2. Lead spawns 3 teammates:

- `api-builder`
- `ui-builder`
- `test-owner`

3. Lead seeds tasks with dependency chain:

- API implementation
- UI implementation (depends on API)
- Regression tests (depends on API + UI)

4. Track in GUI:

```text
/team status
/team tasks
```

5. Team completes work, lead finalizes:

```text
/team clear
/team close
```

---

## 10) Configuration and file examples

This section shows representative file formats used by Teams.

### 10.1 Example team `config.json`

```json
{
  "schema_version": 1,
  "name": "feature-squad",
  "lead_session_id": "sess-lead-123",
  "created_at": "2026-03-19T10:00:00Z",
  "updated_at": "2026-03-19T10:21:00Z",
  "status": "active",
  "members": [
    {
      "name": "api-builder",
      "agent_id": "tm-001",
      "session_id": "sess-tm-001",
      "agent_type": "general",
      "status": "working",
      "current_task_id": "task-001",
      "plan_status": "none",
      "model_override": null,
      "memory_scope": "project",
      "created_at": "2026-03-19T10:01:00Z"
    }
  ],
  "settings": {
    "max_teammates": 8,
    "require_plan_approval": false,
    "auto_claim_tasks": true,
    "hooks": []
  }
}
```

> **Schema note:** `TeamConfig` and `Task` are deserialised with
> `deny_unknown_fields`, so hand-edited files containing unknown keys (e.g.
> a typo'd field name) are rejected on load. Fields omitted above all carry
> `#[serde(default)]` values.

### 10.2 Example `tasks.json`

```json
{
  "team_name": "feature-squad",
  "tasks": [
    {
      "id": "task-001",
      "title": "Implement API endpoints",
      "description": "Add backend endpoint + data wiring.",
      "status": "completed",
      "assigned_to": "tm-001",
      "depends_on": [],
      "created_at": "2026-03-19T10:02:00Z",
      "claimed_at": "2026-03-19T10:03:00Z",
      "completed_at": "2026-03-19T10:20:00Z"
    },
    {
      "id": "task-002",
      "title": "Implement UI flow",
      "description": "Build screens and interactions.",
      "status": "in_progress",
      "assigned_to": "tm-002",
      "depends_on": ["task-001"],
      "created_at": "2026-03-19T10:04:00Z",
      "claimed_at": "2026-03-19T10:21:00Z",
      "completed_at": null
    }
  ]
}
```

### 10.3 Example blueprint spawn-prompts.json

```json
[
  {
    "tool_name": "team_spawn",
    "teammate_name": "security-reviewer",
    "agent_type": "general",
    "prompt": "Perform a focused security review. Check for auth gaps, injection vectors, unsafe shell usage, and unvalidated input."
  },
  {
    "tool_name": "team_spawn",
    "teammate_name": "test-reviewer",
    "agent_type": "general",
    "prompt": "Review test coverage. Identify untested paths, missing edge cases, and fragile assertions."
  },
  {
    "tool_name": "team_spawn",
    "teammate_name": "performance-reviewer",
    "agent_type": "general",
    "prompt": "Analyze performance and resource usage. Focus on expensive loops, repeated I/O, unnecessary allocations, and blocking calls."
  }
]
```

### 10.4 Example task-seed.json

```json
[
  {
    "tool": "team_task_create",
    "input": {
      "title": "Audit authentication boundaries",
      "description": "Confirm session/auth checks protect privileged actions."
    }
  },
  {
    "tool": "team_task_create",
    "input": {
      "title": "Audit command execution safety",
      "description": "Review shell/tool invocation paths for injection risks."
    }
  }
]
```

---

## 11) Reading `/team tasks` output

The command shows a table like:

```text
ID            Title                               Status        Assignee
------------  ----------------------------------  ------------  --------
task-001      Implement API endpoints             completed     tm-001
task-002      Implement UI flow                   in-progress   tm-002
task-003      Add feature regression tests        pending       ---
```

Status meanings (canonical on-disk values in `tasks.json` are snake_case;
the table renders them with hyphens):

- `pending`: waiting to be claimed
- `in_progress`: currently being worked (displayed as `in-progress`)
- `completed`: finished
- `cancelled`: intentionally stopped

Completion is idempotent for the completing agent: the same agent calling
`team_task_complete` again succeeds without mutation (the task records
`completed_by`), but a *different* agent completing an already-completed
task is rejected.

---

## 12) Operational guidance and best practices

- **Always use blueprints** for repeatable team patterns — they save time and reduce errors.
- **Always pass `context`** when creating teams — teammates can't read your mind about which files to target.
- **Call `team_wait`** immediately after `team_create` — don't try to read results before teammates finish.
- **Don't re-spawn blueprint teammates** — they are spawned automatically by `team_create`.
- Keep teammate prompts role-specific and narrow.
- Seed tasks before heavy teammate execution.
- Use `depends_on` to control sequencing across streams.
- Ask teammates to send short, frequent progress messages.
- Use `/team clear` when you want to reset task planning without deleting the team.
- Use `/team close` to exit team context safely in your current session.
- Use `/team delete <name>` only when you are done and want full removal.

---

## 13) Troubleshooting

### "No active team"

Cause: no current team selected in this session.

Fix:

```text
/team show          # list available teams
/team create <blueprint>   # create new team
```

### "Failed to open team"

Cause: team name not found in project-local/global team directories.

Fix:

- Verify team name spelling
- Confirm the team exists under `.codemason/teams/` or `~/.codemason/teams/`

### "teammate(s) still active --- shut them down first"

Cause: destructive operation requested while teammates still in `working` state.

Fix:

- Request teammate shutdown (`team_shutdown_teammate` + `team_shutdown_ack`)
- Retry cleanup/delete after teammates are idle/stopped
- Alternatively, use `/team forcecleanup` to forcibly deactivate and remove
  all teammates (prompts for confirmation before proceeding)

### "teammate(s) still active" with `/team forcecleanup`

Cause: `/team cleanup` failed because teammates are still working, and you
need to force them offline.

Fix:

```text
/team forcecleanup
```

This will prompt for confirmation, then deactivate all active teammates and
clear the team state. Each active teammate is shut down through the unified
immediate-shutdown path (agent loops and poll joins aborted, the member marked
`Stopped` on disk) before the team directory is removed, so no background write
can recreate the directory mid-teardown. Use with caution — any in-progress
work will be lost.

### "Team 'x' was not cleaned up: its config could not be rewritten"

Cause: `/team cleanup` could not write `Disbanded` to the team's `config.json`,
so it stopped instead of removing a directory whose config it could not confirm.
A read-only team directory, a full disk or a lock held by another process all
produce this.

Fix:

- Check the team folder is writable and that `config.json` is intact
- Retry `/team cleanup` once the cause is fixed
- If the folder cannot be written at all, remove it by hand under
  `.codemason/teams/` or `~/.codemason/teams/`, then `/team cleanup` again to
  clear the session state

The team stays active when this happens - the active team, roster and swarm
state are deliberately left alone, so the leftovers stay visible to a retry
rather than being reported as cleared. `its folder could not be removed` is the
same report after the config write succeeded.

### "parse tasks.json: EOF while parsing"

Cause: `tasks.json` exists but is empty (0 bytes). This can happen if a concurrent operation created the file but didn't write content.

Fix: The system now handles empty `tasks.json` files gracefully. If you encounter this with an older version, delete the empty file and retry:

```text
/team clear
```

### Teammates resolving wrong paths

Cause: In older versions, teammates could resolve relative paths against the team directory instead of the project root.

Fix: Ensure you are running the latest version. Teammate sessions now inherit the lead session's working directory (the project root).

### "0 lines read" in teammate output

Cause: In older versions, tool metadata (line counts, file counts) was not persisted to the message store, so the teammate output view couldn't display result summaries.

Fix: Ensure you are running the latest version. Tool metadata is now merged into the persisted message, and the output view displays correct line counts, diff stats, and summaries.

---

## 14) Safety and lifecycle recommendations

- Prefer `close` before `delete`.
- Use `clear` to reset work queue while preserving team composition/history.
- Keep cleanup conservative unless you are sure no teammate is running.
- Avoid manual edits in team files while sessions are active.

---

## 15) Swarm decomposition (`/swarm`)

The `/swarm` command provides fleet-style auto-decomposition. It analyses
your prompt, breaks it into independent subtasks with dependency edges,
creates an ephemeral team, and orchestrates parallel execution.

### Swarm commands

`/swarm <prompt>`, `/swarm --agent <type> <prompt>`, `/swarm status`,
`/swarm cancel` and `/swarm help`; see
[slashcommands/swarm.md](slashcommands/swarm.md#options--subcommands).

### How it works

1. The swarm analyses your prompt using the selected LLM model.
2. It breaks the goal into independent subtasks with dependency edges.
3. It launches a `team-leader` sub-agent, which leads an ephemeral team created
   for it; the tasks and one teammate per subtask are seeded before the leader
   starts. Your session is never the team's lead.
4. Teammates work in parallel on tasks that are ready. The swarm team runs with
   `auto_claim_tasks` **off** and pre-assigns each task to its own teammate (a
   ready task at spawn, a dependent one when it unblocks), so an idle teammate
   never takes another subtask with only its task id.
5. A blocked subtask is spawned once its dependencies complete, with a
   `Results from dependencies` section carrying up to 4 KiB of each
   predecessor's `team_task_complete` result.
6. The leader is a passive supervisor: it never re-assigns tasks or shuts
   teammates down, and keeps calling `team_wait` while any subtask can still
   make progress (a failed or cancelled subtask, and one that depends on such a
   subtask directly or through others, counts as finished). It then synthesises one answer from the
   completed results, naming the subtasks that failed or never ran
   (`SYNTHESIS_SYSTEM_PROMPT` guidance), calls `team_cleanup`, and returns the
   answer to your session like any background `new_agent` result. The swarm
   view reports the per-task tally only.
7. You monitor progress via `/swarm status` and can cancel with
   `/swarm cancel`, which closes the team and cancels its leader.

### Example

```text
/swarm Review the crates/codemason-server directory for security vulnerabilities, test coverage gaps, and performance issues. Write findings to docs/reviews/server-review.md
```

With a default agent type:

```text
/swarm --agent code-review Review the authentication module for OWASP Top 10 vulnerabilities
```

### Swarm vs. manual teams

| Feature | `/team create` | `/swarm` |
|---------|---------------|----------|
| Task decomposition | Manual (blueprint seed tasks) | Automatic (LLM decomposes prompt) |
| Team creation | Requires a blueprint | Ephemeral, auto-created |
| Team lead | A `team-leader` sub-agent | A `team-leader` sub-agent |
| Teammate spawning | Blueprint-driven or manual | Automatic per subtask |
| Dependency management | Manual in task-seed.json | Automatic from decomposition |
| Best for | Structured, repeatable reviews | Ad-hoc, goal-driven parallel work |

---

## 16) Related docs and examples

- Quickstart: `QUICKSTART.md` (Teams section)
- Blueprint location: `[PROJECT]/.codemason/blueprints/teams/`, `~/.config/codemason/blueprints/teams/`, or `~/.codemason/blueprints/teams/`
- Blueprints installed in this repository:
  - `.codemason/blueprints/teams/code-review/`
  - `.codemason/blueprints/teams/parallel-feature/`
  - `.codemason/blueprints/teams/debate/`

Each blueprint directory holds a `README.md`, a spawn-prompt document
(`spawn-prompts.json` - the roster `team_create` executes; `parallel-feature`
carries the prose `spawn-prompts.md` variant) and a `task-seed.json` (the shared
task list `team_create` seeds). Copy one into your own project's
`.codemason/blueprints/teams/` to use it; a hook script can be attached by pointing
the blueprint's hook entry at any executable (e.g. a `teammate-idle.sh` gate).

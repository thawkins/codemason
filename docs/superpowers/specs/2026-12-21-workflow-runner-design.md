# Workflow Format and Runner (phase 1) - Design

Date: 2026-12-21
Status: approved 2026-12-21, phase 1 implemented on branch claude/visual-workflow-management-17747f (not yet merged)
Parent: `docs/plans/VISUALWORKFLOW.md`

## Intent

Let a user save a multi-agent process as a file and run it repeatedly, with
checks, limited retries and human approval between agents. Phase 1 delivers the
file format, the runner and the commands. The visual canvas (phases 2 and 3) is
drawn over the same file and the same run records, so both must be right first.

## Goals

- A workflow is one JSON file that can be reviewed in git.
- It runs the same from the GUI, the terminal UI and `cdmn workflow run`, with no
  window needed.
- A run survives a restart: a person can approve or resume it later.
- An unclear check result is never treated as a pass and never retried
  automatically.
- Only a person can approve an Approval step.

## Non-goals (later phases)

Canvas; Team, For each and Desktop steps; schedules and webhooks; an agent tool
that starts or drafts workflows; HTTP routes; per-step worktrees; cost limits; a
stricter-mode switch for a run.

## Anti-goals (a failure even if it works)

- Step results leaking into the model context of the session that started the run.
- Two processes both advancing one run.
- A workflow file gaining permissions its user has not granted.

## Approaches considered

1. **Dedicated runner over `AgentManager::spawn_sync`** - *proposed.* Each agent
   step is one awaited call that returns the full reply. The existing Agents view and cancellation keep working.
2. **Compile a workflow to a swarm team.** Reuses `TaskStore`, but swarm progress
   is polled by the app, tasks have no failed outcome or branches, and it cannot
   run without a window.
3. **An agent as orchestrator that follows the file.** Least code, but the order
   of steps would depend on a model, so it could skip a check or an approval.

## File format

Location, closest wins as for blueprints: `.codemason/workflows/<name>.json` in
the nearest ancestor that has the folder, then the user config folder's
`workflows/`. The file stem must equal `name`.

```json
{
  "version": 1,
  "name": "implement-and-review",
  "description": "Build a change, test it, review it, then ask me.",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" },
    "reviewer": { "agent": "general" }
  },
  "limits": { "agent_starts": 20, "minutes": 120, "parallel": 4 },
  "steps": {
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Implement: {{inputs.goal}}\nEarlier review, if any: {{steps.review.output}}"
    },
    "test": { "type": "command", "run": "cargo nextest run", "timeout_secs": 1500 },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Does the change meet this goal? {{inputs.goal}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": { "type": "approval", "message": "Accept this change?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ],
  "layout": { "build": [0, 0], "test": [240, 0], "review": [480, 0], "accept": [720, 0] }
}
```

- A role is `agent` plus an optional `model` (`provider/model`).
- Inputs are strings, with `required` or a `default`.
- `limits` are optional. Defaults: 50 agent starts, 240 minutes, 4 parallel steps.
  See "Limits" below.
- `timeout_secs` is optional on `agent`, `command` and `check`. Defaults: 3600 for
  an agent, 120 for a command. `spawn_sync` has no limit of its own, so the runner
  always passes one.
- `layout` is optional and ignored by the runner.
- Unknown fields are errors, so a typo cannot silently change behaviour.

### Steps and exits

| Step | Exits |
| --- | --- |
| `agent` | `done`: the agent completed. `failed`: error, timeout, a reply cut off by the provider, or the agent was cancelled on its own |
| `command` | `done`: exit code 0. `failed`: any other code, timeout, refused or could not start |
| `check` with `role` | From the agent's reply: `confirmed`, `contradicted` or `uncertain` |
| `check` with `run` | Exit 0 is `confirmed`, another code is `contradicted`, timeout, refused or could not start is `uncertain` |
| `approval` | `approved`, `rejected` |

A role check appends an instruction to reply with only
`{"verdict": "...", "reason": "..."}`. A reply that does not parse, or an agent
that errors, is `uncertain`.

### Templates

- `{{inputs.<name>}}` and `{{steps.<id>.output}}` are allowed in prompts and
  approval messages. Any other `{{...}}` is an error.
- **Templates are not allowed in `run`.** Inserting text into a shell command would
  allow injection.
- Step output is wrapped in a tag naming its step and stating that it is data, not
  instructions. Any copy of the closing tag inside it is neutralised.
- Each inserted output is limited to 32 KB, with a visible note when cut. The run
  record keeps an agent's full reply. A command's output is kept as the `Bash` tool
  returns it: already cut to about 30 KB, with secrets removed.
- A step may read any step on a path leading to it, so a join can read every
  branch. A step that was skipped reads as "(step <id> did not run)".
- A step in a loop may also read the check that repeats it. That is empty on the
  first attempt.
- The output of a check is its reason; of an approval, the person's note.

## Execution rules

1. Steps with no incoming links start first.
2. When a step finishes, links matching its exit **fire**; its other links are
   **dead**.
3. A step runs when none of its incoming links is undecided and at least one
   fired. If all are dead it is **skipped**, and its own links become dead.
4. An unlinked `done`, `confirmed` or `approved` ends that path successfully.
5. An unlinked `failed`, `contradicted`, `uncertain` or `rejected` fails the run.
   No new step starts; steps already running finish and are recorded.
6. The run completes when nothing is running, waiting or ready.

Rule 3 covers both parallel joins and either/or branches, so there is no join
setting. In the example, `accept` runs whichever of its two links fires.

### Repeat

`repeat` is allowed only on a check, and only `contradicted` triggers it. The loop
**body** is `from`, the check, and every step on a path between them. While
attempts remain, a contradicted check resets the body and runs it again. When
`max_attempts` total attempts are used, `contradicted` follows its link, or fails
the run if it has none.

`uncertain` never repeats automatically: the result is unknown, so running side
effects again could do harm.

Loops may be nested. When an outer loop resets, inner loops get their full number
of attempts again. The stored attempt number of a step only ever increases, so it
is a record key, not the loop counter; `RunState` works out loop counts by replay.

### Limits

| Limit | When reached |
| --- | --- |
| `agent_starts` | The next agent step is not started and the run fails; running steps finish |
| `minutes` | Running steps are cancelled and the run fails |

`minutes` counts only time when a runner is active, so waiting for approval and
interrupted time are free. Both totals are stored and carry over a `resume`. The
runner enforces them; `RunState` does not know about time.

### Validation

Errors, all reported together with the step they concern:

- an unknown role, step, exit or template name; a missing required field; a step
  id that is not lowercase letters, digits, `-` or `_`
- a cycle in `links`; duplicate links; a workflow with no steps
- `repeat.from` that does not come before the check; `max_attempts` outside 2-10
- a link from inside a loop body to a step outside it, except from the check
- two loop bodies that overlap without one containing the other
- an agent name that is neither built in nor a custom agent. This is a new lookup
  in `codemason-agent`: `resolve_agent` never fails, and turns an unknown name into a
  blank agent (`agent/mod.rs:1402`)

Warning only: two steps that can run in parallel and can both change files, since
all steps share one working folder in this phase.

## Structure

| Part | Contents |
| --- | --- |
| New crate `crates/codemason-workflow` | Types, parsing, validation, templates and the pure `RunState`. Depends only on `serde`, `serde_json` and `thiserror` |
| `codemason-agent/src/workflow/` | Finding files, step executors, the runner, start/approve/reject/cancel/resume |
| `codemason-storage` | Two tables and their queries; schema version 28 |
| `codemason-types` | One event, `WorkflowRunUpdated { session_id, run_id, step_id, status }` |
| `codemason-app-core`, `src/cli.rs` | `/workflow` and `cdmn workflow` over the same service; routing of permission prompts from a run |

`RunState` has two operations: apply a finished step, and report what to do next
(start these steps, wait for these approvals, or finish with this outcome). It
does no I/O. Resuming replays the recorded results in the order they finished, so
a resumed run cannot follow different rules from a live one.

### Running steps

- **Run session.** Each run creates a session of a new kind, `Workflow`, whose
  parent is the session that started it, or none from the CLI. Every step's session
  is a child of the run session. That keeps step results out of the starting
  session's model context.
- **Agent and role check:** `AgentManager::spawn_sync` with the run session as
  parent. That call is not covered by the background-agent cap, so the runner has
  its own process-wide limit, sized from `experimental.max_background_agents`,
  shared by all runs. `limits.parallel` applies per run within it.
  - `spawn_sync` returns success for a cut-off or cancelled reply, so the runner
    also checks the entry's status and `last_message_end_reason`.
  - The runner drains the run session's finished tasks itself. Otherwise their
    entries stay in memory, because no agent loop runs in that session.
- **Command:** the existing `Bash` tool, through the same permission decision as an
  agent's Bash call, including denied-command checks. Each command step gets its own
  session under the run session, because `Bash` keeps the working directory and
  exported variables per session; steps must not share them or race on them.
- **Prompts in a frontend.** Today the app ignores a permission request whose session
  does not lead back to an open session through sub-agent tasks. The app must learn
  from `WorkflowRunUpdated` that a run session belongs to its starting session, and
  accept requests from command steps too, labelled with the workflow and step.
- **Prompts from the CLI.** The CLI never prompts. Without `--yes`, a command that
  needs asking fails its step at once and the message names the command. This needs
  a new non-prompting mode in the shared permission check, which today always
  publishes a request and waits.
- **Unattended agents:** agent steps run under today's sub-agent rules, which skip
  the prompt for write tools but still apply deny rules and path guards. Phase 1
  changes none of this. Starting a workflow is the user's consent, so `run` first
  prints the agents and commands the workflow will use.

### Approval

`AskUserQuestion` is not used: an unanswered question answers itself with its
default after 100 minutes. An approval is instead a stored record:

1. The step is recorded as `waiting`, and the starting session shows the message
   and the command to answer it.
2. Other branches continue. When only approvals remain, the run is `waiting`, the
   runner stops, and nothing is held in memory.
3. `approve` or `reject` stores the decision. If the run is `waiting`, the process
   that received it continues the run. If a live runner owns the run, that runner
   picks the decision up. If the run is `interrupted`, the decision is kept and the
   user is told to run `resume`; approving never repeats unfinished steps.

There is no timeout. No agent tool can approve. `cdmn workflow approve` and
`reject` require an interactive terminal, which an agent's Bash does not have, and
the slash forms are refused in headless `cdmn run`.

### Storage and ownership

- `workflow_runs`: id, name, a copy of the workflow text, inputs, run session,
  status, reason, cancel request, owner token, heartbeat, start and end times.
- `workflow_steps`: run, step, attempt, status, exit, output, reason, step session,
  finish order, start and end times. Key: run, step, attempt. A resumed step gets a
  new attempt; the unfinished one is kept as `interrupted`.

The stored copy means editing a file never changes a run already started.

Run status: `running`, `waiting`, `interrupted`, `completed`, `failed`,
`cancelled`. The last three are final.

One runner owns a run. It claims the run with a random token and updates the
heartbeat every 2 seconds; the same tick notices approvals and cancel requests
from other processes. Every write requires the token, so a runner that lost
ownership, for example after the computer slept, cannot record anything and stops.
A heartbeat older than 60 seconds means the owner is gone.

A `running` run whose owner is gone is shown as `interrupted`. It continues only
when a person runs `resume`, which repeats the unfinished steps. `status` warns
that those steps may already have changed files.

**Cancel** stops new steps, calls `cancel_all` for the run session and for every step
session below it (it reaches direct children only), drops running commands, and
marks the run `cancelled`. As with a Bash timeout today, programs
started by a command can outlive it on Windows.

## Commands

The slash form is `/workflow`; the CLI form is `cdmn workflow` with the same words.

| Command | Does |
| --- | --- |
| `list` | Workflows found, with scope and description |
| `show <name>` | Steps in order, agents, commands and approvals |
| `validate <name>` | Errors and warnings |
| `run <name> [key=value ...]` | Starts a run and prints its id |
| `runs` | Recent runs |
| `status [run]` | Each step's state, attempt, duration and session; latest run by default |
| `approve <run> [step] [note]` | Approves. The step is needed only when several wait |
| `reject <run> [step] [note]` | Rejects |
| `cancel <run>` | Stops a run |
| `resume <run>` | Continues an interrupted run |

Runs can be named by a unique id prefix. The CLI `run`, `resume`, `approve`
and `reject` stay in the foreground while they advance a run, and exit with 0 completed, 1 failed or cancelled, 2 usage or validation
error, 3 waiting for approval. When a decision is only stored, they exit with 0.
`--yes` is not remembered; pass it again on each command that advances a run. Closing the application interrupts its runs.

## Testing

Pure crate, no model or files needed: each validation error; join, branch, skip and
unlinked exits; repeat to success and to the limit; nested loops; output tag
escaping; replay giving the same next steps as the live state.

Runner, with the scripted model in `crates/codemason-agent/tests/support/`:

- the example completes, and a contradicted review reruns `build` with the reason
- an unparseable verdict is `uncertain` and does not repeat
- a denied command fails its step; two parallel commands do not share a folder change
- an approval survives dropping and reopening storage, then the run continues
- a stale owner's write is refused; a second claim of a live run is refused
- cancel stops a running agent step and a sub-agent it started
- a cut-off reply and an unknown agent name are both failures
- a command that needs asking prompts in the app, and fails at once from the CLI
- approving an interrupted run repeats nothing until `resume`
- the starting session's model messages contain no step output

Commands: argument parsing, CLI exit codes, and approval refused without a
terminal. A database at version 27 migrates.

**Done when** the example runs headless with a real model up to the approval, the
process exits with code 3, and approving it in a new process completes the run.

## Documentation

Update SPEC.md, QUICKSTART.md and CHANGELOG.md, and the slash-command catalogue
that mirrors `SLASH_COMMANDS`.

## Calls made after review

An independent reviewer checked this design against the code. These choices came
from that review and are the ones most worth your attention:

1. Reaching the time limit cancels running steps; reaching the agent limit lets them
   finish.
2. Approving an interrupted run does not resume it.
3. An agent step stops after an hour unless its file says otherwise.
4. Command-line runs never prompt; they need `--yes` or existing permission rules.

## Left to the builder

Exact type and function names, SQL details, output wording, and how the service is
passed to the frontends. Follow the automation service as the nearest precedent.

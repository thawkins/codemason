# /loop

> Goal-driven agent loop: /loop opens setup, /loop <agent> <goal> starts, /loop pause|resume|stop|status act on it, /loop help shows usage

## Overview

`/loop` runs a goal-driven agentic loop that drives the selected agent toward
an explicit goal until a stop condition is reached. A run stops when the goal
is achieved, the verification gate decides the outcome, the step or cost
budget is exhausted, or the run is interrupted.

The command has two surfaces: the interactive setup dialog (opened by bare
`/loop`) and the one-shot command form that accepts an agent, optional flags,
and the goal in a single line. Flags may appear in any position and accept
both `--flag value` and `--flag=value` spellings.

## Syntax

```
/loop
/loop help
/loop <agent> <goal>
/loop <agent> [--max-steps N] [--cost_limit N] [--timeout N] <goal>
/loop pause
/loop resume
/loop stop
/loop status
```

Flag rules:

- Flags may appear anywhere in the line, before or after the goal text.
- `--flag value` and `--flag=value` are both accepted.
- `--cost_limit` and `--cost-limit` are both accepted spellings.
- Values must be non-negative integers.

## Options

| Form | Description |
|------|-------------|
| `/loop` (bare) | Opens the interactive setup dialog; no run is started. |
| `help` | Prints the usage help. |
| `pause` | Pauses the running loop after its current step. |
| `resume` | Goes on with the paused loop, or with an ended one that did not reach its goal. |
| `stop` | Ends the running or the paused loop. |
| `status` | Shows the goal, the state, the steps, the tokens and the last check. |
| `<agent>` | Agent preset that runs the loop (e.g. `general`, `rust-coder`). An unknown name runs an empty agent without instructions. |
| `<goal>` | The goal text the loop works toward. Required. |
| `--max-steps N` | Step budget override for this run (non-negative integer). |
| `--cost_limit N` | Token budget override, input and output together (alias `--cost-limit`). |
| `--timeout N` | Seconds that a checkpoint question waits for an answer; without one it counts as denied. |

`pause`, `resume`, `stop` and `status` are commands only when nothing follows them:
`/loop status fix the header` starts the agent `status`. `pause`, `stop` and `status` also
work while the agent works; only stopping a paused loop waits for the end of the turn.

Defaults when flags are omitted:

| Setting | Default |
|---------|---------|
| Max steps | `loop.max_steps` from config (512) |
| Cost limit | No cost limit |
| Checkpoints | Enabled |

## Setup dialog

Bare `/loop` opens the setup dialog with these fields:

| Field | Purpose |
|-------|---------|
| Agent | Agent preset used for the run |
| Goal | The goal text the loop works toward |
| Verify cmd | Optional verification command run by the verification gate; without one, a model checks the goal |
| Scope | Scope globs restricting where the loop may operate |
| Read-only | Read-only globs the loop may read but not modify |
| Tool set | Restricts the tool set available to the loop |
| Max steps | Step budget override |
| Cost limit | Token budget override |
| Checkpoints | Toggles pre-loop snapshot capture on or off |

Dialog keys:

| Key | Action |
|-----|--------|
| Tab / Shift+Tab | Move between fields |
| Up / Down | Move between fields |
| Space | Toggle the Checkpoints field |
| Enter | Confirm and start the loop |

If the goal is missing when a run is requested, the loop reports an error and
re-opens the dialog with the agent pre-selected.

## Pause and resume

A loop is stored while it runs. It pauses with `/loop pause`, when codemason is closed or
crashes, and when its goal was not met in `loop.max_goal_checks` checks or could not be
checked. It never goes on by itself: type `/loop resume`, or press `Resume` on its card in
the `Session map` tab.

- A paused, stopped or failed loop goes on with the steps and tokens it had.
- One that used up its budget gets the same budget again.
- One that reached its goal cannot be resumed.
- A session has one loop: start another one after you have resumed or stopped the paused one.

## Examples

```
/loop
```

Opens the setup dialog.

```
/loop general Fix the failing unit tests in crates/codemason-storage
```

```
/loop rust-coder --max-steps 64 Refactor parse_flags into smaller functions
```

```
/loop rust-coder --max-steps=100 --cost_limit=5000000 --timeout=1800 Make cargo test green
```

```
/loop general --cost-limit 2000000 Diagnose the intermittent GUI scroll panic
```

```
/loop help
```

## Output

- On start the loop reports the goal, agent, and any active overrides, then
  runs step-by-step with the budget enforced.
- Stop conditions: `completed`, `error`, `budget_exhausted`, or `interrupted`.
- With checkpoints enabled, a pre-loop snapshot is captured before the first
  step; after the loop the rollback flow offers restoring it (Enter restores
  the pre-loop snapshot, Esc keeps the changes).
- Without a verify command, a separate model call checks the goal each time the
  agent says that it is done. Not met: the agent gets the reason and goes on.
- With a verify command configured, the verification gate runs after the loop
  and its result participates in the stop decision.

## Configuration

| Config key | Default | Purpose |
|------------|---------|---------|
| `loop.max_steps` | 512 | Default step budget when no `--max-steps` flag is given |
| `loop.cost_limit` | none | Default cost budget when no `--cost_limit` flag is given |
| `loop.checkpoint_timeout_secs` | 120 | Checkpoint timeout in seconds |
| `loop.judge` | true | Check the goal with a model call when there is no verify command |
| `loop.judge_model` | none | The model of that check; none is the model of the session |
| `loop.max_goal_checks` | 10 | Checks that may find the goal not met before the loop pauses |

## Related

- [Loops How-To](../loops.md) -- three examples to run, step by step with pictures
- `/autopilot` -- autonomous operation with auto-approved permissions
- `/resume` -- continue a halted agent run
- `/undo` -- snapshot rollback for file edits
- `codemason.json` `loop` section -- loop defaults and checkpoint timeout
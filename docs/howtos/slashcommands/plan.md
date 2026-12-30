# /plan
> Delegate planning to the plan agent: /plan <task description> | /plan help

## Overview

`/plan` hands a task description to the plan agent, which analyses the
codebase and returns a plan for the requested work. The current
session delegates the description verbatim and waits for the plan agent to
report back. The plan agent is told not to edit files, but
[nothing enforces it](../custom-agents.md#permission-rules).
**After `/plan`, `/agent plan` or `/agent explore`, the agent can change files and run commands
without asking you**, unless a rule denies it. To be asked first, plan with
`general` instead (`/agent general`).
Stop (`Esc`) ends its turn, and messages you queue meanwhile wait for it.

The plan agent's output is analysis, not implementation. Implementation
happens in your normal session after you review the plan - the plan arrives as
a **card in the transcript**, drawn directly after the message that carried it,
with four buttons: `Implement`, `Implement with a swarm`, `Approve` and
`Reject`. Nothing is decided until you press one, and the card never covers the
transcript you are reading it in.

## Syntax

```
/plan <task description>
/plan help
```

An empty description or the `help` token prints the usage line instead of
delegating.

## Options / Subcommands

| Form | Description |
| --- | --- |
| `/plan <task description>` | Delegate the description to the plan agent |
| `/plan help` | Print usage help |

## Examples

Plan a feature:

```
/plan add retry with exponential backoff to the HTTP client
```

Plan a refactor:

```
/plan split the provider registry into per-provider modules
```

Plan an investigation:

```
/plan find why the compaction test flakes on CI and propose a fix
```

Check the usage line:

```
/plan help
```

Plan with explicit scope constraints in the description:

```
/plan redesign the permission check pipeline, touch only crates/codemason-agent/src/session
```

## Output

- The delegation is recorded in the transcript; the plan agent runs and its
  report streams into the message window as the plan agent completes.
- Empty input or `help` prints the usage line:
  `Usage: /plan <task description>` (with the note that implementation
  follows a review of the plan).
- The plan itself arrives as an inline card in the transcript of the session
  that produced it, anchored directly after the message that carried it, with
  one button per decision:

  | Button | What it does |
  | --- | --- |
  | `Implement` | Accept the plan and start implementing it at once |
  | `Implement with a swarm` | Accept the plan and hand its execution to a swarm |
  | `Approve` | Accept the plan and start nothing |
  | `Reject` | Discard the plan and have the plan agent revise it |

  Once decided, the card is replaced in place by a one-line record naming the
  decision, so the transcript keeps a trace without repeating the plan text.
  The card takes no window-scope key: a click (or `Tab` to a button and
  `Enter`) is how it is decided, and the background session's plan never
  blocks the window.
- The current session remains usable after the plan returns; no mode change
  occurs.

## Related

- `EnterPlanMode` - the underlying sub-agent delegation used by `/plan`
- `/mode architect` - switch role mode without delegating
- `/agent` - switch the session's agent entirely
- `/loop` - goal-driven loop execution for carrying a plan out
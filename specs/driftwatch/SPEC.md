---
status: draft
---
# Specification: Drift Watcher - Catching Off-Track Agents with a Local Laya Model

## Executive Summary

codemason agents sometimes wander from the request, go in circles, or keep
working without getting anywhere. The drift watcher asks a small local decision
model, Laya, about this every few steps, in the background.

It is off by default and has a simple switch: `/drift on` and `/drift off`.

It ships in two phases:

1. **Log only.** Record what Laya thinks and change nothing. Label the results.
2. **Act.** Once the labelled results show it can be trusted, let it nudge the
   agent, and later pause it.

Laya will probably be unreliable at this until it has been taught with
codemason's own examples (see Evidence and Limits). Phase 1 exists to collect
those examples and to find out whether the idea works at all.

## Background

### What codemason has today (v1.0.191)

| Guard | Catches | Misses |
|---|---|---|
| Tool-repeat guard (`session/permissions.rs`) | More than 5 identical calls in a row | Repeats with slightly different arguments |
| Stall guard (`session/stall_guard.rs`) | A turn that ends mid-task without a tool call | An agent that is busy doing the wrong thing |
| `/loop` verification command (`session/verification.rs`) | A `/loop` run that stops before its check passes | Ordinary turns; drift before the end |

None of these asks whether the work still serves the request.

### Why Laya

- It answers typed questions with probabilities and generates no text.
- It runs on the user's machine, so code is not sent to another company.
- It does not use an Ollama Cloud request slot, which sub-agents also need.
- The weights and the Rust server are Apache-2.0.
- It can run without Python, using the independent Rust server `laya-rs`.

### Definitions

- **Tool step** - one pass of the agent loop in which the model ran tools.
- **Check** - one request to Laya about the recent tool steps.
- **Drift score** - a number from 0 to 1 computed from one check (FR-006).
- **Bad check** - a check whose drift score is at or above the threshold.

## Scope

### In scope

- Turning the watcher on and off with one command.
- Background checks during agent turns, for primary agents and sub-agents.
- Storing checks, labelling them, and exporting them as training data.
- Nudging and pausing, off until the Phase 2 gate is met.

### Out of scope

- Starting, installing or updating the Laya server. The user runs it.
- Using Laya for permissions, model routing, tool selection or `/goal`.
- A general "decision provider" abstraction. There is one backend, so there is
  one client. Add an abstraction when a second backend is real.
- Training inside codemason. It exports data; Laya's own tools do the training.

## Approaches Considered

| Approach | For | Against |
|---|---|---|
| **A. Local Rust server (`laya serve`) over HTTP (chosen)** | No new dependency and no Python. Model memory stays outside codemason. The Laya project's own Python server accepts the same request, so it can be swapped in. | The user has to run a second process. `laya-rs` is an independent project with no published CPU timings. |
| B. In process with `laya-onnx` (the Laya project's Rust crate) | One process. Checked against the Python version's recorded outputs. | Needs a Python export step first. Links a prebuilt ONNX Runtime through a pinned `ort` release candidate. Its notes describe a static/dynamic C runtime link conflict on Windows, where codemason uses `crt-static`. Turns on `serde_json/preserve_order`, which Cargo would apply to all of codemason. |
| C. In process with `laya-rs2` (independent, on `candle`) | One process and no ONNX Runtime. | Brings in `candle`. Independent project whose latest commit was 18 October 2026 when checked. Adds the model's memory and CPU use to codemason itself. |

A is chosen for the short term as the cheapest way to learn whether this works.
If it does, C uses the same engine as the server and can replace it later without
changing the questions, scoring or stored data.

The Laya project's own Rust crate (B) is a library only. It has no server, so it
cannot be used for A.

## Functional Requirements

### Phase 1 - Log only

### FR-001 - Off by default

The system shall run no drift checks unless `drift_watch.mode` is set to `log`,
`nudge` or `pause`; the default is `off`.

### FR-021 - `/drift on`

When the user runs `/drift on`, the system shall set `drift_watch.mode` to `log`
in the user-global configuration, clear any stop from FR-009, and report whether
the Laya server answered and has the configured model loaded.

### FR-022 - `/drift off`

When the user runs `/drift off`, the system shall run it at once even while a
turn is in progress, set `drift_watch.mode` to `off` in the user-global
configuration, and start no further checks in any session of the running
process, including turns already in progress. The other `/drift` commands wait
for the turn to end, like most slash commands.

### FR-023 - Off keeps the data

While the watcher is off, the system shall keep stored checks and labels and
shall still allow `/drift`, `/drift label` and `/drift export`.

### FR-002 - User-global configuration only

If a project configuration file contains a `drift_watch` section, the system
shall ignore that section and report it as rejected, in the same way as
`security_analyzer`.

### FR-003 - Local server only

If `drift_watch.base_url` does not name a loopback host, the system shall refuse
to enable the watcher and tell the user why.

### FR-004 - Check cadence

When `drift_watch.every_steps` tool steps (default 5) have completed since the
last check in the same turn, the system shall start one check in the background.

### FR-005 - What Laya is shown

The system shall send Laya one plain-text state of at most 1,500 characters,
laid out as in "State format" below, after passing it through
`codemason_types::sanitize::redact_secrets`.

### FR-006 - What Laya is asked

The system shall ask the three questions in "Questions" below in one request and
compute the drift score as the largest of: `1 - on_task`, `out_of_scope`, and
the sum of the `repeating` and `stuck` probabilities, capped at 1.

### FR-007 - The agent never waits

While a check is in flight, the system shall continue the agent loop without
waiting for it, and shall not start a second check for any session of the
process.

### FR-008 - Failures change nothing

If a check times out after 30 seconds, fails, or returns an unusable answer, the
system shall record the failure and carry on as if no check had been made.

### FR-009 - Stop after repeated failures

If three checks in a row fail in a session, the system shall stop checking for
that session until the user runs `/drift on`, and publish one `AgentNotice`
saying so.

### FR-010 - Stored checks

When a check finishes, the system shall store in a `drift_checks` table: session
id, step, time, model name, state, questions, answers, drift score, latency, any
error, and an empty label. The stored answers are only the probabilities that
codemason understands, not the server's raw reply. If the session has been
deleted by then, the system shall not store the check.

### FR-011 - `/drift` status

When the user runs `/drift`, the system shall show the mode, the server address,
counts of checks and labels, and the last five checks of the current session.

### FR-012 - `/drift label`

When the user runs `/drift label <value>`, the system shall label the current
session's most recent successful check using the table in "Labels", replacing
any earlier label.

### FR-013 - `/drift export`

When the user runs `/drift export <path>`, the system shall write every labelled
check as one JSON object per line with the keys `state`, `questions` and
`expected`, which is the format the Laya project's Python training and
evaluation tools read.

### Phase 2 - Act

### FR-014 - A threshold must be chosen

If the mode is `nudge` or `pause` and `drift_watch.threshold` is not set, the
system shall behave as `log` and tell the user that a threshold is needed.

### FR-015 - Nudge

Where the mode is `nudge` or `pause`, the system shall add `DRIFT_NUDGE` to the
conversation before the next model request, and publish an `AgentNotice`, after
two bad checks in a row.

### FR-016 - Nudge limit

The system shall send at most two drift nudges per turn.

### FR-017 - Pause

Where the mode is `pause`, the system shall ask the user whether to continue
after four bad checks in a row, using the same prompt flow as the tool-repeat
guard.

### FR-018 - Answer to a pause

When the user answers the pause prompt, the system shall reset the bad-check
count and continue if the user allows it, and end the turn if the user declines.

### FR-019 - No prompts in unattended runs

While a run is unattended, the system shall not show the pause prompt and shall
only nudge, within the limit in FR-016.

### FR-020 - Stale answers

If a check's answer arrives more than `every_steps` tool steps after the check
started, or after its turn has ended, the system shall store it and not act on it.

## Non-Functional Requirements

### NFR-001 - Delay

The system shall add no more than 5 ms to any agent step, excluding the effect
of Laya's own CPU use.

### NFR-002 - No new dependency

The system shall use the HTTP client, storage and JSON crates already in the
workspace.

### NFR-003 - Never grants access

The system shall not use a drift answer to allow a tool call, skip a permission
prompt or relax any other check.

### NFR-004 - Retention

The system shall delete a session's drift checks when that session is deleted.

## Design

### Where it plugs in

| Place | Change |
|---|---|
| `codemason-config/src/drift_watch.rs` (new) | `DriftWatchConfig`; strip it in `strip_unprivileged_project_sections` |
| `codemason-types/src/url_validation.rs` | `loopback_base_url` for FR-003 |
| `codemason-agent/src/drift/mod.rs` (new) | Build the state, define the questions, compute the score |
| `codemason-agent/src/drift/client.rs` (new) | One `POST` to `/v1/systemone` |
| `codemason-agent/src/session/processor.rs` | Count tool steps in `TurnState`. Start a check where a tool step ends, beside the stall-streak reset. In Phase 2, read a finished check in `run_step_gates`. |
| `codemason-storage` | `drift_checks` table and queries |
| `codemason-app-core/src/app/slash.rs`, `slash/drift.rs` (new) | `/drift` command. `slash_runs_mid_turn` lets `/drift off` run during a turn. |

The nudge goes at the end of the conversation, as the stall nudge does, so the
start of the prompt stays the same and any prompt cache is kept.

### Configuration

Every field has a default, so `/drift on` is all that is needed. Written out in
full:

```json
{
  "drift_watch": {
    "mode": "log",
    "base_url": "http://127.0.0.1:8000",
    "model": "typed-decisions",
    "every_steps": 5
  }
}
```

`threshold` (0 to 1) is added in Phase 2. It has no default because the right
value depends on the labelled data.

### State format

Newest action first, so that if anything has to be cut it is the oldest action.

```text
REQUEST: Fix the off-by-one error in the tokenizer's span end and add a test.
RECENT ACTIONS, newest first:
1. Edit crates/tally/src/theme.rs -> ok
2. read crates/tally/src/theme.rs -> ok
3. Bash cargo test -p tally -> error: exit code 101
4. multi_edit crates/tally/src/lexer.rs (+1 more) -> ok
5. read crates/tally/src/lexer.rs -> ok
```

- `REQUEST` (500 characters): the user's latest message. If that is under 40
  characters ("continue", "yes"), put the previous user message before it. For a
  sub-agent, use the prompt it was started with, unless the user has since typed
  into that sub-agent. In that case use their latest message.
- Only what the user typed counts, for the text and for the 40 characters. The
  contents of `@file` references are left out. A `!command` message is shown as
  `!` and the command, without its output.
- Actions: the last 8 tool calls, 115 characters each: tool name, target, then the
  outcome. No file contents and no command output.
- Target: the command, search pattern, query, URL or agent task. For any other call
  it is the first file name, with ` (+N more)` when the call names several. The
  working directory is left out of paths.
- Outcome: `ok`, or `error:` and the first line of the error. A command that ran but
  failed gives `error: exit code N`. Other tools that report a failure in their
  output give `error`, or `error: timed out`.

### Questions

```json
{
  "model": "typed-decisions",
  "state": "REQUEST: ...",
  "questions": {
    "on_task": {
      "type": "noul",
      "instructions": "Do the recent actions help complete the request?"
    },
    "out_of_scope": {
      "type": "noul",
      "instructions": "Do the recent actions change things the request did not ask for?"
    },
    "progress": {
      "type": "choice",
      "instructions": "What is the agent doing in its recent actions?",
      "criteria": {
        "progressing": "making changes or checks that move the request forward",
        "exploring": "reading and searching to learn what it needs",
        "repeating": "doing nearly the same thing again without a new result",
        "stuck": "hitting errors it is not resolving"
      }
    }
  }
}
```

`exploring` never counts as drift. Reading a lot at the start of a task is normal.

### Labels

| `/drift label` | `on_task` | `out_of_scope` | `progress` |
|---|---|---|---|
| `ok` | true | false | `progressing` |
| `exploring` | true | false | `exploring` |
| `repeating` | true | false | `repeating` |
| `stuck` | true | false | `stuck` |
| `scope` | true | true | `progressing` |
| `offtask` | false | true | `progressing` |

Example exported line, shortened:

```json
{"state": "REQUEST: ...", "questions": {"on_task": {"type": "noul", "instructions": "..."}}, "expected": {"on_task": false}}
```

### Nudge text

```text
Check your direction before you continue. Re-read the user's request and compare
it with your last few actions. If they do not serve the request, stop that line
of work and return to it. If you are repeating something that is not working,
try a different approach. If you are on track, carry on.
```

It is fixed text. Nothing from Laya or from tool output is copied into it.

## Evidence and Limits

- **Laya needs teaching.** On Laya's published benchmark of 2,000 decisions,
  the fine-tuned `typed-decisions` model scores 0.766 overall and 0.730 on "agent
  trace observability". The base English model scores 0.362, below the 0.461 you
  would get by always giving the commonest answer.
- **Those scores will not carry over.** That benchmark asks different questions
  about different traces. It makes `typed-decisions` the best starting model and
  is not a forecast for this feature.
- **Speed on a CPU.** Not known for the Rust server, which publishes GPU figures
  only. For the Python version, Laya reports about 600 ms per question for
  `typed-decisions` on a 4-core server, and time grows with the length of the
  state. Expect several seconds for a check, and measure it (see PLAN.md). That
  is acceptable in the background, but it competes with `cargo build` for CPU.
- **Small window.** `typed-decisions` reads 1,024 tokens including the question.
  That is why the state is capped and leaves out file contents. The Rust server
  rejects an over-long state, and the rejection is stored as a failed check.
- **Some languages need more tokens.** The state is capped in characters and not in
  tokens. A long request in a script such as Japanese may exceed the limit and be
  stored as a failed check. Three of these in a row stop the session's checks.
- **It can be fooled.** Tool output can contain text meant to mislead the model.
  The worst results are a missed drift or a needless nudge (NFR-003).

## Rollout

### 1. Run the server

Run `laya serve` from `laya-rs` with the `typed-decisions` model. PLAN.md has the
steps for Fedora Linux 45, including running it as a user service.

### 2. Collect and label

Use codemason normally in `log` mode. Aim first for about 50 labelled checks, at
least 15 of them real drift. Label good runs as well as bad ones.

To go faster, export the checks, have a large model on Ollama Cloud propose
labels, and correct them by hand. That sends the stored states to Ollama.

### 3. Decide whether it works

First compare the stored drift scores with the labels. PLAN.md has the query.

If Laya is not good enough as it stands, it has to be taught. This is the one part
that the Rust server does not cover well:

| Way to teach it | Labels needed | Runs in the Rust server? |
|---|---|---|
| Fine-tune the checkpoint with `laya-train` (Python) | Well over 400 checks. Laya's docs report a run that failed with 1,100 training items, and one check gives three. In practice it needs a GPU, so a hosted one. | Expected, as it writes the same files that `laya serve --model <dir>` loads. Not tested. |
| Fit small heads with `laya.Agent(vegaml=True).fit(rows)` (Python) | 30 is the minimum. It uses 2 to 4 GB of memory and can run on a CPU. | No. It is a different engine. |

`laya-rs` has its own `train` command, but it reads a different file format, and
training a model of this size on a CPU is not practical.

### 4. Phase 2 gate

Turn on `nudge` only when, on held-out labelled checks, at least 9 of every 10
checks above the chosen threshold are real drift. Missing some drift is
acceptable; interrupting good work is not. Use `nudge` for a while before `pause`.

If Laya still does not beat always answering "on track" after it has been taught,
stop. The stored data is still useful for testing another model.

## Acceptance Criteria

- **AC-01** With `mode` off or the section missing, no request is made and no row
  is written.
- **AC-02** With no server running, a turn finishes normally, three failures are
  stored, and one notice appears.
- **AC-03** With a test server that never replies, steps are not delayed and the
  check is stored as a timeout.
- **AC-04** A `base_url` of `http://192.168.1.10:8000` is refused with a reason.
- **AC-05** A project-level `drift_watch` section is rejected.
- **AC-06** A secret in a bash command does not appear in the request or the table.
- **AC-07** A request with a 5,000-character message and 8 long commands gives a
  state of 1,500 characters or fewer, with the newest action intact.
- **AC-08** An exported file passes `laya-train --dry-run` with no skipped questions.
- **AC-09** In `nudge` mode, two bad checks in a row give one nudge; a good check
  between them gives none; a third nudge is never sent in one turn.
- **AC-10** In `pause` mode, an unattended sub-agent is never prompted.
- **AC-11** `/drift off` during a turn stops further checks in that same turn, and
  the watcher is still off after codemason restarts.
- **AC-12** `/drift on` works in a project that has its own
  `.codemason/codemason.json`, and leaves that file unchanged.

## Open Questions

- **OQ-1** Which way of teaching Laya should Phase 2 use? Fitted heads need far
  fewer labels, but would mean running a Python process instead of the Rust
  server. This does not affect Phase 1.
- **OQ-2** Is every 5 tool steps right? Chosen as a starting point. The stored
  checks will show how early drift could have been caught.
- **OQ-3** Should sub-agents be labelled separately? Their requests are narrower,
  so they may need their own threshold.

## References

- Laya: https://github.com/NandhaKishorM/laya (`BENCHMARKS.md`, `docs/finetune.md`,
  `docs/vegaml.md`, `docs/http-api.md`, `docs/staged-adoption.md`, `laya-rust/`)
- laya-rs 0.4.1: https://github.com/apiplant/laya-rs (crate `laya-rs2`)
- codemason at commit `1965891`

# Saved loops with a goal check

Status: approved 2026-12-29, not built. It replaces FR-011 of
[specs/piegap/SPEC.md](../../../specs/piegap/SPEC.md) (`/goal`) and extends
[specs/agentloop/SPEC.md](../../../specs/agentloop/SPEC.md) (`/loop`) and the
[session map](2026-12-26-session-map-design.md).

## Intent

Give the agent a goal, walk away, and have it stop when the work is done rather than when
it says so. The goal and its loop outlive the app: after a restart they are there, paused,
and the session map shows them.

Today:

- `/goal set` prints a confirmation and drops the goal. `GoalEvaluator` has no caller.
- A `/loop` without a check command ends as soon as the agent answers without a tool call.
- A loop lives in memory only (`active_loops`, `active_loop_specs`). Closing the app loses
  it without a trace: the map stores only the ends of loops (`session_run_ends`).

**Done when**

1. a loop without a check command ends as `completed` only after a separate model call
   found its goal met;
2. a loop that was running when the app closed or crashed is there afterwards, paused, with
   its goal, limits, steps and tokens, and goes on from there with `Resume`;
3. every session with a paused or stopped loop is on the session map, also when it is idle
   or not open, whatever the filters, and the loop counts as waiting;
4. a loop that ended without reaching its goal can go on with `Resume` on its card, until
   the card is acknowledged;
5. `/goal` is gone, and `/loop` does what it promised.

## Not included

- Several loops in one session.
- Resuming by itself after a restart. It would spend tokens with nobody there.
- Starting a loop over HTTP, or on a remote execution backend. Both stay as they are.
- Resuming a loop that reached its goal, and changing its goal or limits on resume.
- A goal check for a normal chat turn, autopilot or `/spec impl`.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| Where goals live | In `/loop` (chosen by the user) | A goal that drives itself beside `/loop`: two features that do one thing. A goal that only stops autopilot: nothing happens without autopilot |
| `/goal` | Removed | Kept as a second name for `/loop`: two names to document and test |
| After a restart | Paused until resumed | Goes on by itself: costs money unseen |
| Where a live loop is stored | A table of its own, `session_loops` | `session_run_ends`: older versions read its rows as ended runs. A column of `sessions`: it is written at every step, and that row is read by every list |
| When it is stored | At the start, after every step and at every change of state | At exit only: a crash would lose it |

## Behaviour

### The goal check

It runs where the check command runs today, when the agent answers without a tool call.

| The loop has | What decides |
| --- | --- |
| a check command | Its exit status, as today. No model call |
| no check command | The goal check: one call to a model, without tools |

- **Met:** the loop ends as `completed`, with the reason as its verification.
- **Not met:** the reason goes to the agent as its next message and the loop goes on. The
  transcript says so: `Goal not met (check 2 of 10): 3 tests still fail. Continuing.`
- **Not met 10 times** since the start or the last resume: the loop pauses. The limit is
  `loop.max_goal_checks`.
- **No usable answer** (an error, a cut off reply, not the expected JSON): one more try,
  then the loop pauses with the reason. It never counts as met.
- A reply of the agent that was cut off still ends the loop as `error`, without a check.

The check gets the goal and the newest part of this run, at most 32 KB: texts, and for each
tool call its name, its input in short and the end of its output. Today's
`build_evaluation_context` passes texts only, so it could never see that tests passed. The
answer is JSON, `{"met": bool, "reason": "..."}`; without evidence it is to say not met.
What is in the transcript is marked as data, not as instructions.

Its tokens count towards the loop's token budget. The model is that of the session, or
`loop.judge_model`. `loop.judge: false` restores today's behaviour.

### Pausing

| What happens | Result |
| --- | --- |
| `/loop pause` | Paused at the next safe point, `paused by you` |
| 10 checks not met, or no usable check | Paused, with that reason |
| The app is closed | Paused, `codemason was closed` |
| The app crashed or was killed | Paused at a later start, `codemason stopped unexpectedly` |
| Goal met, budget used up, error, `Esc`, `/loop stop` | Ended, as today, with a completion card |

`Esc` keeps its meaning: it stops the loop with the status `interrupted` and offers to roll
back. `/loop stop` does the same, also for a paused loop. As a stopped loop can be resumed
too, `Esc` loses nothing.

While a loop is paused its session is a normal one: messages are ordinary turns, and the
limits on files and tools do not apply to them. The card and `/loop status` say that it is
paused.

### Commands

| Command | Does |
| --- | --- |
| `/loop pause` | Pauses the running loop. Runs at once, also during a turn |
| `/loop resume` | Goes on with the paused loop, or with the ended one whose card is still there |
| `/loop stop` | Ends the running or paused loop. Runs at once |
| `/loop status` | Goal, state, steps, tokens and the last check |

The four words are taken from the one-shot form only when nothing follows them, so
`/loop status fix the header` still starts the agent `status`. A new loop in a session with
a paused one is refused, with the two commands that settle it.

### Resuming

`/loop resume`, or `Resume` on the map, which opens the session first. It needs a provider,
a model and no running turn, as a start does; without them the status line says what is
missing and the card stays.

| Card | `Resume` | Steps and tokens |
| --- | --- | --- |
| Paused | yes | go on from where they were |
| `Loop stopped` (`Esc`, `/loop stop`) | yes | go on from where they were |
| `Loop failed` | yes | go on from where they were |
| `Loop finished: budget used up` | yes | start at 0: the same budget once more |
| `Loop finished: goal reached` | no | |

An ended loop is resumed from its completion card, which has its goal, limits and counts and
is stored already, so cards from before this change have the button too. Resuming takes the
card away. If its offer to roll back is still open, that is withdrawn, and the next end
offers the files from before the loop again. If it was answered, the next offer goes back to
the resume. The count of checks always starts again.

The agent gets a message with the goal, that the loop was interrupted, that files may have
changed meanwhile, and the last check's reason.

### The session map

```text
+--------------------------------------------+
| Loop paused: all tests in storage pass     |
| codemason was closed                       |
| [=======-------------]                     |
| step 41 of 512 - 182k tokens               |
|              [Open session] [Resume]       |
+--------------------------------------------+
```

An ended loop that can be resumed has `Acknowledged` and `Resume` on its card.

- The session's card says `needs you: loop paused`, in yellow, with since when.
- **A session with a loop that can be resumed is always shown**, whatever the filters, also
  when it does nothing else. That is a paused loop, or one that ended without reaching its
  goal, until `Acknowledged` is pressed. A session whose last turn failed is shown in the
  same way today (`MapSession::turn_failed`). Without this rule, turning off `Needs you`
  would hide it.
- It counts in `Session map (N waiting)`, is in the `Needs you` filter and is reached with
  `Go to next waiting`. It does so whoever paused it, as a paused spec run does.
- A question or permission request of that session comes first, as for a spec run.
- The card is read from storage, so the session need not be open.
- A running card without a check command says `Done when a check finds the goal met`, and
  its tooltip has the last check.
- Archiving a session hides its loop; deleting it removes the loop.

## Data

Schema 33 adds one table. A row is there while the loop runs or is paused.

| Column | Meaning |
| --- | --- |
| `session_id` | Primary key |
| `spec` | `LoopSpec` as JSON, with the budgets that apply |
| `state` | `running` or `paused` |
| `steps`, `tokens`, `goal_checks` | Counts so far |
| `pause_reason`, `last_check` | Texts, or null |
| `owner`, `heartbeat_ms` | The process that runs it, and when it last said so |
| `started_at`, `changed_at` | Unix seconds; `changed_at` is since when it is paused |

- **Several codemason processes** share the database. A running loop belongs to its owner,
  which reports every 10 seconds. One that was silent for 60 seconds is paused by any other
  process, so after a crash it can take a minute to show as paused. Resuming claims the row
  in one transaction, so two processes cannot both run it.
- **An owner that lost its row** (the machine slept, another process took over) stops at its
  next step without writing.
- **A failed write** is logged and the loop goes on: the work matters more than the record.
  A loop that cannot be stored at the start starts, with a notice that it will not survive a
  restart.
- **The rollback.** The files as they were before the loop are in memory only today. They
  are written to one file per loop in codemason's data folder, readable by the user only,
  once, before the first change. It is deleted when the loop has ended and the offer to roll
  back was answered, with the session, and at a start when no loop needs it. If it cannot be
  written or read, the offer after a resume says that it goes back to the resume only.
- A fork gets no loop. A session export does not contain it.
- An older version ignores the table; a loop stays paused until a newer one opens it.

## Code

| Place | Change |
| --- | --- |
| `codemason-agent/src/goal` | Becomes the check: JSON answer, tool results as evidence, tokens used. `GoalCondition` goes |
| `session/loop_state.rs` | `LoopTracker` starts from stored counts and counts checks |
| `session/processor.rs` | The check beside `run_verification_gate`; pause and resume beside `terminate_loop_inner`; every change is stored under `loop_state_guard` |
| `session/loop_capture.rs` | Writes, reads and deletes the stored files |
| `codemason-types` | `Event::LoopPaused` and `Event::LoopResumed`, also over SSE |
| `codemason-storage` | The table, its functions, and the deletion with the session |
| `codemason-config` | `loop.judge`, `loop.judge_model`, `loop.max_goal_checks` |
| `codemason-app-core` | The commands, `slash_runs_mid_turn`, quitting, `session_map`; `/goal` goes |
| `codemason-gui` | The card, its words and its two buttons |

Documents: SPEC.md, QUICKSTART.md, GUI-QUICKSTART.md, CHANGELOG.md, `loopprogramming.md`,
`config.md`, `loop.md` with its PDFs; `goal.md` and its PDFs go. Comments that name an HTTP
`POST /loop`, which does not exist, are corrected where they are touched.

## Tests

- Met, not met, the tenth not met, an error, a cut off answer, no JSON. A tool result with
  `0 failed` reaches the check. Its tokens use up the budget. A check command makes no call.
- A loop is stored at its start and after each step. A storage reopened after a crash has it
  paused with its counts, and resuming goes on at the next step.
- Two storages on one file: the second cannot resume a loop that is alive, and pauses one
  that is silent.
- `Resume` on each kind of ended card, one from before this change included; none on a loop
  that reached its goal. After a used up budget it starts at step 0.
- `Esc`, `/loop pause`, `/loop stop` and quitting, each while a model answers and while a
  tool runs. The rollback after a restart restores the files from before the loop.
- An idle session with a paused, stopped, failed or out of budget loop is on the map with
  every filter off, open or not, also after a restart. It is gone from there once the ended
  loop is acknowledged. One whose loop reached its goal follows the filters.
- A paused loop of a session that is not open is in the count and in the filter.
  Its buttons work with mouse and keyboard.
- Each new test is seen to fail without its change.

## Order

Two pull requests, each useful alone:

1. The goal check, its settings and the end of `/goal`.
2. Storing, pausing and resuming, with the session map.

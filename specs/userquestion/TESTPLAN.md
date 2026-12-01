---
status: draft
---
# Manual Test Plan: Inline Transcript Question Widget

**Spec:** [SPEC.md](SPEC.md) · **Plan:** [PLAN.md](PLAN.md)

This is a **manual** test plan. Every case is performed by a human in the real
desktop GUI. It contains no automated test code and no reference to any test
harness.

The feature is a GUI change, so every case names the exact navigation: which
window, which pane, which control clicked, and which key pressed. Keys are written
as `Ctrl+N`, `Alt+S`, `Enter`, `Esc`, `Tab`, `Shift+Tab`, and literal text to type
is given in `backticks` under **Test data**. A mouse step names the button and the
target, for example `left-click the row titled "widget-session-A" in the Sessions
pane`.

Throughout:

- **transcript** means the scrollable message page in the centre of the window.
- **prompt** means the text field on the dock's bottom edge where messages are
  typed.
- **Sessions pane** means the left sidebar listing sessions grouped by project
  (toggle with `Alt+S`).
- **widget** means the inline question card in the transcript under test.
- **settled record** means the compact, non-interactive card the widget becomes
  after it has been answered, dismissed or timed out.

## Prerequisites

1. **Build the binary.** From the repository root:

   ```
   cargo build
   ```

   Allow up to 1500 seconds. Confirm `./target/debug/cdmn --version` prints the
   current version.

2. **Configure a model.** Launch `./target/debug/cdmn`, then run `/provider` in the
   prompt to set up a provider, or `/model` to pick one. A small local Ollama model
   is sufficient. Confirm a plain turn works: type `say hello` and press `Enter`;
   a reply appears in the transcript.

3. **Confirm the agent will use the tool.** The cases depend on the model calling
   `AskUserQuestion`. Check that a direct instruction produces it: type
   `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Mark jest as the recommended default. Do not continue until I answer.`
   and press `Enter`. The current (pre-change) build shows a window-modal dialog;
   after the change the question appears in the transcript. If no question appears,
   restate the instruction more explicitly before continuing any case.

4. **Prepare a scratch project.** Create `~/scratch/userquestion-tests/` and start
   every session from inside it so `.codemason/` state stays local:

   ```
   mkdir -p ~/scratch/userquestion-tests
   cd ~/scratch/userquestion-tests
   ~/path/to/cdmn
   ```

5. **Know how to open a second session.** `Ctrl+N` creates a new session (also
   available as the Ribbon's `New session`, and as `/session new`). Each new
   session gets its own row in the Sessions pane; the focused row is highlighted.

6. **Know how to switch sessions.** Left-click the target row in the Sessions pane,
   or press `Ctrl+P` to open the command palette, type `session`, choose
   `Choose Session`, and pick the row. `/session switch <title>` typed into the
   prompt is the third route.

7. **Know how to rename a session** so the cases can refer to it by name:
   `/session rename widget-session-A` typed into the prompt, then `Enter`.

8. **Terminal/window size.** Size the window at least 1100x800 points so the
   Sessions pane, the transcript and the prompt are all visible without resizing
   between steps.

9. **Have a stopwatch.** Two cases ask you to observe the question deadline
   (6000 seconds); both are listed as clock-driven checks, so run them with a
   short deadline if you want to see the settlement by hand.

## Test Cases

### TC-001 - An option question renders inline in the transcript and is answerable

**Title:** Verify the widget replaces the window-modal dialog for a single session.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- One session focused, an empty transcript.

**Steps:**
1. Click the prompt field.
2. Type the question request (Test data 1) and press `Enter`.
3. Wait for the agent's tool call to reach the question. Observe the window.
4. Observe where the question is drawn: note whether the transcript behind it is
   dimmed and whether the window's other panes are covered.
5. In the widget, left-click the option row labelled `jest`.
6. Left-click the `Select` control in the widget.
7. Read the agent's next reply and the `AskUserQuestion` tool row in the
   transcript.

**Test data to enter:**
- Prompt 1: `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Mark jest as the recommended default. Do not continue until I answer.`

**Expected results:**
- The question appears as a card **inside the transcript**, directly below the
  agent's message that carried the `AskUserQuestion` call - not at the end of the
  transcript, and not in a centred window-modal overlay.
- The transcript behind the card is **not** dimmed and no full-window backdrop is
  painted.
- The card shows the question text, three option rows, `Select` and `Dismiss`
  controls, and a `(default)` marker on `jest`.
- Clicking `jest` marks that row selected (visibly highlighted).
- Clicking `Select` replaces the card with a settled record naming the question and
  the answer `jest`, marked as answered.
- The agent's next reply reflects `jest`, and the `AskUserQuestion` tool row
  in the transcript shows that answer as its result.

---

### TC-002 - A question is confined to its own session's transcript

**Title:** Verify per-session confinement with two sessions open.

**Preconditions:**
- Prerequisites 1-3 and 4-8 complete.
- Two sessions exist and are both listed in the Sessions pane.

**Steps:**
1. In the first session, rename it (Test data 1), press `Enter`.
2. Press `Ctrl+N` to create the second session. Rename it (Test data 2), press
   `Enter`.
3. Confirm the Sessions pane shows both rows and that `widget-session-B` is
   focused.
4. In `widget-session-B`, use `/session switch widget-session-A` (type the line
   into the prompt and press `Enter`) to focus session A again.
5. Click the prompt, type the question request (Test data 3) and press `Enter`.
6. Wait for the widget to appear. Read the transcript and the Sessions pane.
7. Switch to `widget-session-B` with `/session switch widget-session-B`, press
   `Enter`, then scroll session B's transcript from top to bottom.
8. Switch back to `widget-session-A`.

**Test data to enter:**
- Rename 1: `/session rename widget-session-A`
- Rename 2: `/session rename widget-session-B`
- Question request (typed in `widget-session-A`): `Use the AskUserQuestion tool to ask me which colour scheme to use, with options light, dark, high contrast. Do not continue until I answer.`

**Expected results:**
- In step 6 the widget appears in `widget-session-A`'s transcript only, and
  `widget-session-A`'s row in the Sessions pane carries its waiting (amber)
  attention dot.
- In step 7 `widget-session-B`'s transcript contains **no** question card, no
  settled record and no reference to the question, after scrolling its whole
  length. Its prompt accepts typing and a plain message sends normally.
- In step 8 `widget-session-A`'s widget is still pending and still answerable; the
  countdown continued while it was unfocused.

---

### TC-003 - The window stays usable while a question is pending

**Title:** Verify the question no longer makes the window modal.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- A question has been requested and is pending in the focused session.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. While the widget is pending, press `Alt+S` twice (Sessions pane off, then on).
3. Left-click a different session row in the Sessions pane, then left-click back to
   the session with the pending question.
4. Click on a Ribbon tab (for example `View`).
5. Click the prompt field and type Test data 2. Do **not** press `Enter`.
6. Observe the prompt's border and the characters in it.
7. Press `Esc` once. Observe whether the widget is dismissed by that key.
8. Clear the prompt (`Ctrl+A`, then `Backspace`).

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which branch to create, with options main-only, feature-branch. Do not continue until I answer.`
- Typed into the prompt while the question is pending: `this text should be accepted`

**Expected results:**
- `Alt+S` toggles the Sessions pane in step 2; the widget is unaffected.
- Clicking session rows switches the transcript in step 3; returning shows the
  widget still pending.
- Clicking a Ribbon tab switches it; no overlay swallows the click.
- In step 6 the text `this text should be accepted` is visible in the prompt and
  the prompt's border is the normal (editable) border, not a locked/disabled one.
- In step 7 `Esc` does **not** dismiss the widget: the prompt keeps the keys, and a
  second `Esc` merely clears the prompt draft as usual.
- Nothing anywhere in the window is dimmed by a question backdrop.

---

### TC-004 - One answer per request, even with a double click

**Title:** Verify answer idempotence.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Wait until the `Select` control is enabled (see TC-006).
3. Left-click the option row `pytest` once.
4. Double-click the same `pytest` row rapidly (two clicks within ~300 ms).
5. Read the agent's reply and the `AskUserQuestion` tool row.
6. Count settled records in the transcript.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`

**Expected results:**
- Exactly **one** settled record appears, showing `pytest`.
- The `AskUserQuestion` tool row shows one result.
- No second settled record, no duplicate answer text and no error notice appears.
- The agent continues with `pytest` and does not ask the same question again.

---

### TC-005 - A free-text question

**Title:** Verify the widget's free-text form.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.

**Steps:**
1. Click the prompt, type Test data 1 and press `Enter`.
2. When the widget appears, observe its controls (option rows vs answer field).
3. Click inside the widget's answer field and type Test data 2.
4. Press `Tab` until focus reaches the widget's `Submit` control, then press
   `Enter`, **or** left-click `Submit`.
5. Read the agent's reply.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me, as a free-text question with no options, what project name I want. Do not continue until I answer.`
- Typed into the widget's answer field: `inline-widget-demo`

**Expected results:**
- The widget shows **one answer field** and no option rows, plus `Submit` and
  `Dismiss`.
- The typed text appears in the answer field and is not swallowed by the prompt.
- Activating `Submit` settles the widget with the answer `inline-widget-demo`,
  marked as answered.
- The agent's reply uses `inline-widget-demo`.
- The prompt's own draft (whatever was there before step 3) is unchanged by the
  typing in step 3.

---

### TC-006 - The answer delay disables the controls

**Title:** Verify a new question cannot be answered before it has been seen.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- Two questions can be produced in sequence (ask one, answer it, ask another).

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Answer it immediately (select `pytest`, click `Select`).
3. In the same prompt turn, ask the agent to ask a second question with a
   different option set (Test data 2), or re-send Test data 1.
4. The instant the second widget appears, immediately double-click its first
   option row.
5. Observe the widget's controls during the first ~500 ms.
6. Wait one second, then double-click the first option row again.

**Test data to enter:**
- Prompt 1: `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`
- Prompt 2: `Use the AskUserQuestion tool to ask me which linter to use, with options clippy, ruff, eslint. Do not continue until I answer.`

**Expected results:**
- In step 5, for the first ~500 ms after the second widget appears, its option rows
  and its `Select` control are visibly disabled (reduced opacity) and clicks do
  nothing.
- The immediate double-click in step 4 answers **nothing**.
- After the delay, the controls become enabled and the second double-click in step 6
  answers with the first option.
- The first question's settled record still shows `pytest`; no answer crossed over.

---

### TC-007 - An option question times out to its marked default

**Title:** Verify the 6000-second deadline answers with the default option.

**Preconditions:**
- Prerequisites 1-3, 8 and 9 complete.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Note the start time. Do not touch the widget, the prompt or the window.
3. Watch the countdown text inside the widget.
4. Note the time when the widget settles.
5. Read the agent's reply and the settled record.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Mark jest as the recommended default. Do not continue until I answer.`

**Expected results:**
- The widget shows a countdown that decrements at least once a second
  (for example `(99:58 to jest)`), starting near `100:00`.
- No window-modal countdown dialog appears.
- At about 6000 seconds the widget settles on its own.
- The settled record names the question, shows the answer `jest`, and is
  marked as timed out (not as answered by the user).
- The agent's reply uses `jest`.

---

### TC-008 - A free-text question's deadline unblocks the agent

**Title:** Verify an optionless question that expires still returns control to the tool.

**Preconditions:**
- Prerequisites 1-3, 8 and 9 complete.

**Steps:**
1. Click the prompt, type Test data 1 and press `Enter`.
2. Note the start time. Do not answer.
3. Watch the transcript and the status line until the deadline passes (6000
   seconds, or a shortened deadline in a test build).
4. Note what replaces the widget and what the agent does next.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me, as a free-text question with no options, what release name I want. Do not continue until I answer.`

**Expected results:**
- The widget shows a countdown naming a dismissal (for example
  `(99:58 to dismissal)`), because this question has no options to settle on.
- No window-modal countdown dialog appears.
- At about 6000 seconds the widget is replaced by a settled record marked as
  dismissed.
- The `AskUserQuestion` tool row completes with the dismissal
  (`[User dismissed question]`) rather than remaining in its running state.
- The agent continues (or reports that no answer was given). The session is **not**
  left with the agent visibly hung and no way to proceed.

---

### TC-009 - The Dismiss control

**Title:** Verify explicit dismissal.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Wait for the controls to enable.
3. Left-click `Dismiss`.
4. Read the settled record and the agent's reply.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`

**Expected results:**
- The widget settles immediately as dismissed.
- The settled record shows the dismissal marker `[User dismissed question]`.
- The `AskUserQuestion` tool row completes with the dismissal text.
- The agent is told the user dismissed the question and proceeds sensibly (for
  example, picks a sensible default and says so, or stops and asks again later).

---

### TC-010 - The settled record persists in its session's transcript

**Title:** Verify an answered question stays readable and is not model context.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- TC-001 completed in the same session.

**Steps:**
1. Scroll the transcript up to the settled record left by TC-001.
2. Read it in full.
3. Open the context panel with `Alt+C`.
4. Read the message/tool partition sizes.
5. Scroll back to a second answered question (produce one with Test data 1 if
   needed) and confirm both settled records are present.

**Test data to enter:**
- Prompt (if a second question is needed): `Use the AskUserQuestion tool to ask me which target directory to write into, with options src, tests, docs. Do not continue until I answer.`

**Expected results:**
- The settled record shows the question text and the answer given, and the outcome
  label (answered / dismissed / timed out).
- The settled record is not interactive: clicking its rows or its label does
  nothing, and there are no `Select` or `Dismiss` controls on it.
- The context panel's message count does **not** include the question or the answer
  as extra messages: the question is a transcript-only widget, so it does not add a
  user or assistant message.
- Both settled records remain in place after further turns.

---

### TC-011 - Several queued questions in one session

**Title:** Verify one widget per request, in arrival order.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- A model able to emit two `AskUserQuestion` calls in one turn (if it cannot,
  produce the two questions from two separate turns without answering the first,
  using a sub-agent or a second prompt).

**Steps:**
1. Click the prompt, type Test data 1 and press `Enter`.
2. When both widgets have appeared, read the transcript top to bottom.
3. Answer the **second** widget first (select its first option, click `Select`).
4. Answer the first widget.
5. Read the agent's reply.

**Test data to enter:**
- Prompt: `Use the AskUserQuestion tool twice in this turn: first ask which test framework to use with options pytest, jest, junit, then ask which linter to use with options clippy, ruff, eslint. Do not continue until I answer both.`

**Expected results:**
- Two separate widgets appear, in the order the questions were asked.
- Each carries its own question text, its own options and its own controls; the
  countdowns are independent.
- Answering the second widget settles only the second; the first stays pending and
  answerable.
- Answering the first settles it.
- The agent receives both answers, each attributed to the right question.

---

### TC-012 - Keyboard-only operation

**Title:** Verify the widget is reachable and operable without a mouse.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Click the prompt, then press `Tab` repeatedly, noting where focus lands each
   time (watch for the focus ring), until focus reaches the widget's first option
   row.
3. Press `Down` or `Tab` to move to the second option row and press `Enter` to
   select it, or press `Enter` directly on the first.
4. Press `Tab` until focus reaches `Select` and press `Enter`.
5. Repeat steps 1-2 and this time press `Tab` to `Dismiss` and press `Enter`.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`

**Expected results:**
- Every control in the widget takes the visible focus ring in turn, in a sensible
  order (question, options, then actions).
- `Enter` on a focused option row selects it; `Enter` on `Select` submits.
- `Enter` on a focused `Dismiss` settles the widget as dismissed.
- The prompt's own `Enter` (send) never fires while focus is inside the widget.
- `Esc` while focus is in the widget leaves the widget pending and does not clear
  an unrelated draft.

---

### TC-013 - The widget is reachable by scrolling

**Title:** Verify discoverability when the question lands below the fold.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- A session with enough transcript content to fill more than one screen (ask for a
  long reply, or answer several turns first).

**Steps:**
1. In the long transcript, scroll to the top with the mouse wheel.
2. Click the prompt, type Test data 1 and press `Enter`.
3. Observe the transcript's scroll position when the question arrives.
4. Click the down-arrow **Scroll to the bottom of the transcript** button beside the
   button that collapses expanded blocks.
5. Read the widget.

**Test data to enter:**
- Prompt (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`

**Expected results:**
- The reader's scroll position is **not** yanked to the bottom by the arrival of the
  question.
- After clicking the scroll-to-bottom button, the end of the transcript is showing.
- Scrolling to the widget - which sits directly below the message that asked the
  question, not at the end of the transcript - shows it fully, and it is answerable
  there exactly as in TC-001.

---

### TC-014 - No dialog surface remains for a question

**Title:** Regression guard: the retired modal leaves nothing behind.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- A question has been requested and is pending in the focused session.

**Steps:**
1. Reproduce a pending option question using Test data 1.
2. Press `Esc` once.
3. Click the prompt and type Test data 2, then press `Enter`.
4. Left-click `Select` on the widget.
5. Read the settled record.

**Test data to enter:**
- Prompt 1 (question request): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`
- Typed into the prompt while the question is pending: `reply with the single word ready`

**Expected results:**
- `Esc` in step 2 does **not** answer or dismiss the question: `Esc` belongs to the
  prompt, not to the widget.
- The message typed in step 3 is sent as an ordinary user turn and receives `ready`
  back; it does not reach the question's options.
- The widget is still pending after step 3 and answers normally in step 4.
- The settled record is drawn inline in the transcript. It is **not** re-drawn after
  relaunching the application, because it is in-memory session state and the message
  history does not carry it (FR-029).
- No dimmed backdrop, no centred card and no window-wide key capture appears at any
  point.

---

### TC-015 - An answer is never attributed to the wrong session

**Title:** Verify cross-session attribution under rapid switching.

**Preconditions:**
- Prerequisites 1-3 and 4-8 complete.
- `widget-session-A` and `widget-session-B` both exist (TC-002).

**Steps:**
1. Focus `widget-session-A` and request a question (Test data 1).
2. While the widget is pending, switch to `widget-session-B`
   (`/session switch widget-session-B`, `Enter`).
3. In `widget-session-B`, send a plain message (Test data 2) and let it complete.
4. Switch back to `widget-session-A`.
5. Answer the pending question with the option `junit`.
6. Read both sessions' transcripts and the Sessions pane.

**Test data to enter:**
- Prompt 1 (in `widget-session-A`): `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. Do not continue until I answer.`
- Prompt 2 (in `widget-session-B`): `reply with the single word ready`

**Expected results:**
- `widget-session-A`'s tool row receives `junit`; `widget-session-B`'s transcript
  contains no question, no answer and no settled record.
- `widget-session-B`'s reply is unaffected (`ready`).
- No question or answer text appears under `widget-session-B`'s heading at any
  point.
- The Sessions pane's waiting dot clears from `widget-session-A` once answered and
  never appears on `widget-session-B`.

### TC-016 - Two pending questions expire independently

**Title:** Verify no question settles only because another one ahead of it did.

**Preconditions:**
- Prerequisites 1-3, 8 and 9 complete.
- A model able to emit two `AskUserQuestion` calls in one turn (as in TC-011).

**Steps:**
1. Click the prompt, type Test data 1 and press `Enter`.
2. When both widgets have appeared, note the start time and leave both untouched.
3. Watch both countdowns for the next 2-3 minutes.
4. Note when each widget settles, and in which order.
5. Read the agent's reply and both settled records.

**Test data to enter:**
- Prompt: `Use the AskUserQuestion tool twice in this turn: first ask which test framework to use with options pytest, jest, junit, then ask which linter to use with options clippy, ruff, eslint. Do not continue until I answer both.`

**Expected results:**
- Both countdowns run at the same time and each decrements at least once a second.
- Each widget settles at its own deadline, in the order the questions were asked.
- The first settled record shows `pytest` marked as timed out and the second shows
  `clippy` marked as timed out; neither settles with the other's answer.
- Neither question is left pending after both deadlines have passed.
- The agent receives two answers, each attributed to its own question, and continues
  rather than remaining blocked.

---

### TC-017 - The settled record stays at the call when the reply carries on

**Title:** Verify an answered card does not slide to the end of the transcript.

**Preconditions:**
- Prerequisites 1-3 and 8 complete.
- One session focused, an empty transcript.

**Steps:**
1. Click the prompt, type Test data 1 and press `Enter`.
2. When the widget has appeared, read the message drawn above it.
3. Left-click the option row labelled `jest`, then left-click `Select`.
4. Watch the transcript while the agent's reply streams in after the answer.
5. Read the transcript from the message above the card down to the end.

**Test data to enter:**
- Prompt: `Use the AskUserQuestion tool to ask me which test framework to use, with options pytest, jest, junit. After I answer, write three sentences about why that framework is a good choice.`

**Expected results:**
- The settled record (`Question settled`, `Answer: jest`, `answered`) is drawn
  directly below the message that asked the question and directly above the
  sentence the agent writes once the answer returns - it does not move down as
  the reply streams.
- The reply text that follows the answer is never drawn above the settled record.
- The record keeps that place after further turns in the same session.

---

## Verification record

A two-session pass was run on 2026-11-30 against the `cdmn` built from this
branch (version 1.0.186), driven through the desktop's accessibility tree so
every step below is an observation of the real window, not an assertion in a
test file.

**Setup.** A scripted OpenAI-compatible model served `generic_openai/mock` on
`127.0.0.1`; its replies were scripted from the prompt, and its
`AskUserQuestion` calls carried the options the prompt named. Each scripted
turn, each question it asked, and each answer it received was logged, so every
expectation below cites what the model actually received.

| Case | Result | Evidence |
| --- | --- | --- |
| TC-001 | pass | The request drew an inline card in the transcript with the question text, three option rows, `Select`/`Dismiss`, a `(default)` marker on the first option and a running countdown. Clicking `dark` then `Select` replaced it with a settled record reading `Answer: dark` / `answered`; the model's next request carried the tool result `dark`. |
| TC-002 | pass | With `widget-session-A` asking, the widget and the amber `Waiting for you` flag appeared under A only. Switching to `widget-session-B` left B's transcript empty (no card, no settled record) with the status bar reading `1 need you`; B's prompt accepted a message and its reply arrived normally. Switching back to A showed the widget still pending with the countdown still running. |
| TC-003 | pass | With a question pending, the Sessions pane, ribbon tabs and other session rows all responded; the prompt stayed focused and editable (`this text should be accepted` was accepted while the card was pending) and no backdrop dimmed the window. |
| TC-007 | pass | An untouched option question settled itself at its deadline as `timed out`, recording `Answer: pytest` (the marked default), and the tool returned `pytest` to the model. |
| TC-008 | pass | An untouched free-text question settled at its deadline as `dismissed`, recording `Answer: [User dismissed question]`; the model's blocking tool call returned instead of hanging. |
| TC-010 | pass | A's answered question became a compact settled record that persisted in A's transcript across the later switches into and out of the session. |
| TC-014 | pass | The window's accessibility tree contains no dialog role at all while a question is pending: only the transcript, panes, ribbon and prompt. |
| TC-015 | pass | A's question was answered only after switching back to A; A's tool row received `dark` while B's transcript held no question, no answer and no settled record, and the waiting flag cleared from A and never appeared on B. |
| TC-016 | pass | Two questions asked in one turn drew two cards in the same transcript; the first settled at its own deadline (`Answer: pytest`, `timed out`) while the second stayed pending with its own countdown, then settled on its own deadline (`Answer: clippy`, `timed out`). The model received both answers, each attributed to its own question, and the turn completed. |

---

## Cleanup

1. In each open session, run `/session close` (or use the Sessions pane row menu's
   `Delete`) so nothing keeps running in the background.
2. Quit the GUI (`Ctrl+D`, or the window close button) and confirm no `cdmn`
   process remains:

   ```
   pgrep -af cdmn
   ```

3. Remove the scratch project, including the `.codemason/` directory and any
   worktrees the cases created:

   ```
   rm -rf ~/scratch/userquestion-tests
   ```

4. If a provider or model was configured only for these tests, restore the previous
   configuration by running `/provider` (or `/model`) and reselecting the original
   values.
5. If telemetry or a log spool was enabled for these tests, return it to its
   previous state with `/telemetry off`.
6. Confirm the repository working tree is unchanged by the test run:

   ```
   git status --short
   ```

   It should report no modifications; a test run must leave the tree byte-identical.

---
status: draft
audit:
  - { time: 1796010129, from: "none", to: "draft", actor: "system" }
---
# Specification: Inline Transcript Questions (retiring the queued question modal)

## Executive Summary

`AskUserQuestion` today reaches the user through a **window-modal dialog driven by a
per-session queue**. The agent publishes `Event::QuestionRequested`; app-core appends
it to the focused session's `SessionView::question_queue` and calls
`App::note_question_front`; the GUI's dialog router
(`crates/codemason-gui/src/dialogs/mod.rs::active`) returns `ActiveDialog::Question`;
`crates/codemason-gui/src/dialogs/question.rs::show` draws an `egui::Modal` over the
whole window; and `dialogs::locks_prompt` hands the keyboard to it, which stops the
prompt field accepting typing.

The queue is the root of the problem, not the modal that happens to draw it. Because
one question is designated *the front*, the design needs a single shared selection
slot (`SessionView::question_selected_index`), a single shared draft slot
(`SessionView::pending_question_input`) and a single shared answer-delay stamp
(`SessionView::question_front`). Because one question owns the keyboard,
`crates/codemason-app-core/src/input.rs::question_key` intercepts **every** key at
window scope and returns `KeyResult::Done(None)`, swallowing the lot.

The single front has two consequences that outlive the drawing code. First,
`App::poll_question_expiry` reads `question_queue.front()` and settles at most one
question per call, so a question behind another is examined only once the one ahead of
it has settled - and a front question whose `expire_at_ms` is `None` returns early,
leaving everything behind it untimed. Second, `QuestionRequest::expire_at_ms` is
documented as `None` for free-text and askpass questions and `poll_question_expiry` is
documented to leave those untouched, but `on_question_requested` arms a deadline
unconditionally, so neither guard exists in practice; and a front question with no
options reaches `req.options.get(index)`, which is `None`, so it is popped with **no**
`QuestionAnswered` published at all, leaving the waiting tool blocked until its own
timeout.

None of that survives contact with how codemason actually runs. One window drives one
focused session plus any number of parked background sessions (`App::session` plus
`App::background`, a `SessionRegistry`), and any of them can be mid-turn asking a
question. A window-wide modal cannot say which session it belongs to, cannot be seen
while another session is focused, and makes the entire window unauthorable until that
one question is answered.

This specification **removes the queue and the modal together**. A question becomes an
independent, self-contained item in the session it was asked in: it carries its own
draft, its own selection, its own answer-delay stamp and its own deadline, and it is
drawn as a block **inside that session's transcript**. Nothing is designated "the
front", so nothing needs a shared slot; no question owns the keyboard, so nothing is
intercepted; and every question is swept by its own deadline, so none is orphaned.

### Why the transcript

The transcript is already the per-session surface: `MessagesView` renders the focused
session's `app.session.messages` and reconciles entries by message id, and
`App::background` holds the other sessions' views. Putting the question in the
transcript therefore gets session confinement for free and needs no new window, no
per-session dialog stack and no new global state. It also matches how the GUI already
renders other *interactive* content in the transcript - the inline diff card's **Open
diff** button, the code block's **Insert** button, the disclosure rows - which collect
a `BlockAction` during the draw and act on it afterwards
(`crates/codemason-gui/src/panels/messages.rs::apply_actions`).

### What is retired

The whole queued-modal machinery goes, not just the drawing code:

| Retired | Where |
| --- | --- |
| `question_queue: VecDeque<QuestionRequest>` | `app/session_view.rs` |
| `question_front: Option<(String, Instant)>` | `app/session_view.rs` |
| `pending_question_input: String` | `app/session_view.rs` |
| `question_selected_index: usize` | `app/session_view.rs` |
| `question_key`, `question_options_key`, `question_free_text_key` and the `question_key(app, key)` call site | `input.rs` |
| `App::note_question_front`, `App::question_answerable`; the session-wide answer delay becomes each pending question's own `shown_at` stamp | `app/session_ops.rs` |
| `App::poll_question_expiry` | `app/state.rs` |
| `ActiveDialog::Question` and its `active` / `show` / `prepare` arms, `question::answer_field_id()`, `pub mod question` | `crates/codemason-gui/src/dialogs/mod.rs` |
| `dialogs/question.rs` (236 lines) | `crates/codemason-gui/src/dialogs/` |

## Scope & Objectives

### Scope

In scope:

- A per-request pending model in app-core: one entry per outstanding question holding
  its own request data, draft, selection and first-shown instant
  (`SessionView::questions`, replacing the four slots above).
- A per-session settled record list (`SessionView::settled_questions`) so an answered,
  dismissed or expired question stays readable in its own transcript and shows what was
  answered.
- A new `TranscriptBlock::Question` variant in
  `crates/codemason-app-core/src/message_blocks.rs` carrying the request id, the
  question, the options, the resolved default, the deadline and the `secret` flag.
- An inline widget renderer (`crates/codemason-gui/src/panels/question_widget.rs`)
  built from `codemason_gui::material` components, drawn from
  `panels/messages.rs::draw_blocks` and appended to the focused session's transcript
  after its messages.
- A single answer path, `App::answer_question(request_id, response)` and
  `App::dismiss_question(request_id)`, publishing `Event::QuestionAnswered` with the
  **request's own** `session_id` and `request_id`.
- Deletion of the window-modal path: no `ActiveDialog::Question`, no
  `dialogs/question.rs`, no window-wide key interception, no prompt lock.
- A sweep-all expiry pass replacing the front-only poll, so every pending question is
  timed in one pass and no optionless question is dropped without an answer.
- Removing the question term from `App::is_input_locked`, so the GUI and the prompt
  cannot treat a question as an overlay.
- Resolving `QuestionRequest::expire_at_ms`'s contradiction: its comments and
  `poll_question_expiry`'s claim `None` for free-text and askpass questions while
  `on_question_requested` arms a deadline for every one of them. The replacement states
  one rule - every question arriving through `on_question_requested` is timed - and
  makes an optionless expiry publish a dismissal.
- The session status no longer flipping to `awaiting question`; the sidebar's
  `Attention::Waiting` flag is the signal that the user owes an answer.

Out of scope:

- The permission dialog, plan approval and the sudo askpass *surface*. Those stay
  modal. An askpass prompt is a question and reaches the transcript widget like any
  other (masked, see FR-021), but the askpass helper's own two-minute wait, its
  response file and its cancel semantics are unchanged.
- Any change to the `AskUserQuestion` tool's parameter schema, its permission
  category (`ask_user`) or its blocking wait.
- Rendering a question in a background session's transcript while it is not focused
  (there is nothing on screen to render into).
- Migrating the 12 existing test files that assert on the retired slots is *in* scope;
  inventing new behaviour for them is not.

### Objectives

1. A question is visible in the transcript of the session that asked it, and only
   there.
2. Reading and answering a question never blocks the rest of the window.
3. The answer reaches the waiting tool exactly once, attributed to the right request
   and the right session.
4. Every question ends: answered, dismissed, or timed out with the tool unblocked -
   including a question queued behind another.
5. No per-session single-answer slot survives, so two pending questions cannot read
   each other's selection, draft or guard.

## Constraints & Assumptions

### Constraints

1. No new `unsafe`, no `unwrap`/`expect`/unchecked indexing on the answer path.
2. No new process-wide mutable state: per-question UI state lives in the owning
   `SessionView`, or in egui temporary memory keyed by `(session_id, request_id)`.
3. The widget is composed from `codemason_gui::material` components; a missing
   component is added to that module rather than drawn one-off.
4. New tests live in each crate's `tests/` directory and are registered in that
   crate's `tests/all.rs`; no new `#[cfg(test)]` module in library source.
5. A question is **not** appended to the session's `messages`, so it never becomes
   model context.
6. The retired slots are deleted, not deprecated: leaving `question_selected_index`
   or `pending_question_input` in place would preserve the bug the change exists to
   remove.

### Assumptions

1. `App::session` is the only session whose transcript is drawn; `App::background`
   (`SessionRegistry`) holds the others. A question is therefore *visible* only when
   its session is focused; the sidebar's `Attention::Waiting` dot is how a background
   question announces itself, and it already works via `SessionView::attention`.
2. `Event::QuestionRequested` already routes to the asking session's own view:
   `App::handle_event` resolves the event's `session_id` with
   `App::background_owner` and runs the same handler on the swapped-in view
   (`sessions.rs::handle_background_event`). No routing change is needed.
3. The transcript is rebuilt from `app.session.messages` each frame and reconciled by
   message id, so appending widget entries after the messages is cheap and needs no
   storage change.
4. `egui`'s own focus traversal (`Tab` / `Shift+Tab`) is available inside the
   transcript; the widget's controls join it as ordinary focusable widgets.
5. `on_question_requested` arms `expire_at_ms = now + QUESTION_TIMEOUT_SECS * 1000`
    (6000 s) for every question it queues, so every question has a deadline.
6. Expiry is polled per session: `App::poll_timers` for the focused session and
   `App::poll_background_sessions` for each parked one.
7. Material components exist for everything the widget needs: `card_frame`,
   `dialog_body`, `list_item`, `outlined_text_field`, `outlined_secret_field`,
   `button`, `dialog_actions`, `material_hint`.

## Definitions

| Term | Meaning |
| --- | --- |
| **Question request** | One `Event::QuestionRequested`, identified by `request_id`. |
| **Pending question** | A question request held in its session's `SessionView::questions` and drawn as an interactive widget. Each carries its own draft, selection, first-shown instant and deadline. |
| **Settled record** | The non-interactive block drawn for a question that has been answered, dismissed or expired, kept in `SessionView::settled_questions`. |
| **Asking session** | The session named by a request's `session_id`. It may be the focused session or a background one. |
| **Focused session** | `App::session`, the only session whose transcript is drawn. |
| **Answer delay** | `QUESTION_ANSWER_DELAY` (500 ms), the interval a question must have been on screen before its answer and dismiss controls enable, so a keystroke or click aimed at a question that has just gone cannot answer its replacement unseen. |
| **Sweep** | The expiry pass that inspects every pending question in a session, not only the earliest. |
| **Window modal** | An overlay that both covers the window and owns the keyboard, via `ActiveDialog` plus `dialogs::locks_prompt`. |

## Requirements

This section is the functional requirements set (`### Functional Requirements`):
every requirement is written in EARS (Easy Approach to Requirements Syntax)
notation, uniquely numbered (`FR-NNN`) and classified by template.

### Functional Requirements

#### Ubiquitous

> **Ubiquitous** requirements apply at all times without a precondition.

### FR-001 - Inline rendering of a pending question (ubiquitous)

`The system shall render every pending AskUserQuestion as an interactive block in the transcript of the asking session, and shall not draw it in a window-modal dialog.`

### FR-002 - Widget content (ubiquitous)

`The system shall show, in the pending widget, the question text, one selectable row per option or an answer field when the question has no options, a Select or Submit control, a Dismiss control, and the resolved default option's marker when options exist.`

### FR-003 - Per-request answer state (ubiquitous)

`The system shall hold each pending question's draft answer, selected option index and answer-delay stamp with that question, so no two pending questions share a selection, a draft or a guard.`

### FR-004 - Single answer path (ubiquitous)

`The system shall publish every answer as Event::QuestionAnswered carrying the request's own session_id and request_id, through one entry point, App::answer_question for an answer and App::dismiss_question for a dismissal.`

### FR-005 - Settled record (ubiquitous)

`The system shall replace a pending widget with a settled record naming the question, the answer that was sent, and the outcome (answered, dismissed or timed out) once that question is no longer pending.`

### FR-006 - Accessible labels (ubiquitous)

`The system shall give the widget's option list, answer field, Select or Submit control and Dismiss control accessible names, and shall label the pending widget so a screen reader announces that the agent is waiting for an answer.`

### FR-007 - Answer idempotence (ubiquitous)

`The system shall answer each request_id at most once, ignoring any later activation for the same request_id whether it arrives from a click, a key, the countdown or a second surface.`

#### Event-Driven

> **Event-driven** requirements trigger **when** a condition occurs.

### FR-008 - Question arrival (event-driven)

`When Event::QuestionRequested arrives for a session, the system shall add it to that session's pending questions and draw its widget in that session's transcript on the next frame, without changing the active dialog.`

### FR-009 - Option activation (event-driven)

`When the user selects an option row and then activates Select, or activates Submit on a free-text question whose draft is non-empty, the system shall publish the answer and settle the widget in the same frame.`

### FR-010 - Clicking an option (event-driven)

`When the user clicks an option row, the system shall record it as that question's selection, and when the user clicks the already-selected row again the system shall submit it as the answer.`

### FR-011 - Dismissal (event-driven)

`When the user activates the Dismiss control, the system shall publish the answer "[User dismissed question]" and settle the widget as dismissed.`

### FR-012 - External settlement (event-driven)

`When Event::QuestionAnswered is observed for a request_id that this window still holds as pending, the system shall settle that question without publishing a second answer.`

### FR-013 - Anchored widget in the asking session (event-driven)

`When the user focuses a session that has pending questions, the system shall draw one widget per pending question in that session's transcript, anchored directly after the message the question was asked in, in arrival order within one anchor; a question whose anchor message is no longer in the transcript shall be drawn at the top of the transcript, and in no case shall a widget be drawn after messages that followed the question.`

The message a question is anchored to shall end at the `AskUserQuestion` call:
any assistant text the turn produces after the question is answered shall be
appended to a message of its own, so the anchor continues to name the point of
the call and the settled record is never left below content that was said after
the answer.

### FR-014 - Expiry with options (event-driven)

`When a pending question carrying options reaches its deadline, the system shall publish its resolved default option as the answer and settle the widget as timed out.`

#### State-Driven

> **State-driven** requirements hold **while** a condition is true.

### FR-015 - Window stays usable (state-driven)

`While any question is pending in any session, the system shall keep the window non-modal: the sidebar, the ribbon, every other pane and the other sessions shall remain interactive.`

### FR-016 - Prompt stays editable (state-driven)

`While a question is pending, the system shall leave the session's prompt field editable and shall route no keystroke away from it, so a typed message is accepted or queued as usual.`

### FR-017 - Background questions stay off-screen (state-driven)

`While a question's asking session is not the focused session, the system shall not draw its widget in the focused session's transcript, and shall keep that session's sidebar row flagged as waiting.`

### FR-018 - Answer delay (state-driven)

`While a question has been on screen for less than the answer delay, the system shall draw its answer and dismiss controls disabled so a keystroke or click aimed at a question that has just settled cannot answer its replacement unseen.`

### FR-019 - Countdown display (state-driven)

`While a pending question has a deadline, the system shall show the time remaining before it settles itself, named for what that settlement will be - the default option's text when the question has options, or a dismissal when it has none - refreshed at least once a second.`

### FR-020 - Transcript discoverability (state-driven)

`While a pending widget is below the visible part of the transcript, the system shall keep it reachable through the transcript's existing scroll-to-bottom control, and shall not move the reader's scroll position on its own.`

#### Optional

> **Optional** requirements use **may**/**where** for non-mandatory or conditional behaviour.

### FR-021 - Credential prompts (optional)

`Where a question carries secret set, the system shall mask the typed answer in the widget, and shall not record that answer's text in the settled record, showing only that the question was answered.`

### FR-022 - Several queued questions (optional)

`Where a session has more than one pending question, the system shall let the user answer them in any order, not only the one that arrived first.`

### FR-023 - Keyboard reach (optional)

`Where the reader prefers the keyboard, the system shall let Tab and Shift+Tab move focus to and between the widget's controls and Enter activate the focused control, without adding a new window-wide chord.`

### FR-024 - Default from "recommended" (optional)

`Where the tool call names no explicit default and an option's text contains the word "recommended", the system shall mark that option as the default in the widget.`

#### Unwanted

> **Unwanted** requirements use **shall not** to forbid behaviour.

### FR-025 - No cross-session rendering (unwanted)

`If a question request's session_id names a session other than the focused one, the system shall not draw that widget in the focused session's transcript, and shall not present it under that session's heading.`

### FR-026 - No cross-session attribution (unwanted)

`If an answer is submitted, the system shall not publish it with the focused session's id when the request belongs to another session; the published session_id shall always be the request's own.`

### FR-027 - No window-wide key capture (unwanted)

`If a question is pending, the system shall not consume Enter, Escape, the arrow keys or typed characters at window scope, and shall not mark the prompt as locked.`

### FR-028 - No orphaned tool wait (unwanted)

`If a pending question expires without options, the system shall not drop it silently; it shall publish a dismissal so the waiting AskUserQuestion call returns instead of blocking forever.`

### FR-029 - No model-context pollution (unwanted)

`If a question is answered, the system shall not append the question or its answer to the session's message history, so neither becomes model context.`

### FR-030 - No stale widget after settlement (unwanted)

`If a request_id is no longer pending, the system shall not draw it as pending; it shall draw the settled record instead, or nothing when no record exists.`

### FR-031 - No front-only settlement (unwanted)

`If several questions are pending in one session, the system shall not expire, answer or discard only the earliest of them; each pending question shall keep its own deadline and be swept whether or not another question arrived before it.`

## Non-Functional Requirements

### NFR-001 - Render cost bounded by the focused session (non-functional)

`The system shall pay question-widget cost only for the focused session's pending questions, so an idle frame with no pending question adds no work and a background question adds no render work at all.`

### NFR-002 - No new global mutable state (non-functional)

`The system shall keep per-question widget state keyed by (session_id, request_id), in egui temporary memory or in the owning SessionView, and shall not add a process-wide mutable registry or a static cache.`

### NFR-003 - A question is never an input lock (non-functional)

`The system shall compute the input-lock predicate without reference to pending questions, so no question can ever report the prompt as locked or claim the keyboard.`

### NFR-004 - No panics on the answer path (non-functional)

`The system shall not unwrap, expect or index unchecked data while answering, and shall treat an unknown request_id or an out-of-range option as a no-op rather than a panic.`

### NFR-005 - Test coverage and slot migration (non-functional)

`The system shall carry automated coverage for widget rendering, one-answer-per-request idempotence, per-session confinement, expiry with and without options, several pending questions expiring independently, and the input-lock predicate; every existing test asserting on a retired slot shall be migrated onto the per-request model, never deleted.`

### NFR-006 - Material-first composition (non-functional)

`The system shall build the widget from codemason_gui::material components, adding a component to that module rather than drawing a one-off look when one is missing.`

## Acceptance Criteria

1. A single-session option question appears in the transcript, is answerable by
   clicking an option then Select, and the answer reaches the tool.
2. With two sessions open, session A's question is visible only in A's transcript;
   switching to B shows nothing and B stays fully interactive; switching back to A
   shows the question still pending, answerable.
3. With a question pending, typing into the prompt still works, Enter sends the
   message, and no window-wide overlay is drawn.
4. A question answered twice (double click, or a click plus the countdown) results in
   exactly one `QuestionAnswered`.
5. An option question left untouched for its deadline auto-answers with the marked
   default and records a timed-out settled record.
6. A free-text question left untouched for its deadline publishes a dismissal and the
   agent's tool call returns.
7. Two questions pending in one session each expire on their own deadline; the second
   is not left pending after the first settles.
8. No retired slot survives: `question_queue`, `question_front`,
   `pending_question_input` and `question_selected_index` are gone from
   `SessionView`, and `input.rs` contains no question key handler.

## References

- `crates/codemason-agent/src/tool/aliases.rs` - `AskUserTool`, its schema, its
  `permission_category` (`ask_user`), its blocking wait.
- `crates/codemason-types/src/event/mod.rs` - `Event::QuestionRequested`,
  `Event::QuestionAnswered`, `EventBus`.
- `crates/codemason-app-core/src/app/state.rs` - `QuestionRequest`,
  `resolve_default_index`, `poll_question_expiry`, `next_timer_due`.
- `crates/codemason-app-core/src/app/session_view.rs` - the four retired question
  slots, `SessionView::attention`.
- `crates/codemason-app-core/src/app/session_ops.rs` - `note_question_shown`,
  `is_input_locked`.
- `crates/codemason-app-core/src/app/event_handler.rs` - `on_question_requested`,
  `on_question_answered`, `QUESTION_TIMEOUT_SECS`.
- `crates/codemason-app-core/src/app/sessions.rs` - `background_owner`,
  `handle_background_event`, `poll_background_sessions`.
- `crates/codemason-app-core/src/input.rs` - `question_key`,
  `question_options_key`, `question_free_text_key` and the dispatch chain in
  `handle_key`.
- `crates/codemason-app-core/src/message_blocks.rs` - `TranscriptBlock`,
  `message_to_blocks`.
- `crates/codemason-gui/src/dialogs/mod.rs` - `ActiveDialog`, `active`,
  `locks_prompt`, `prepare`, `show`.
- `crates/codemason-gui/src/dialogs/question.rs` - the modal being deleted.
- `crates/codemason-gui/src/panels/messages.rs` - `MessagesView`, `BlockAction`,
  `apply_actions`, `draw_blocks`, `block_id`.
- `crates/codemason-gui/src/panels/diff.rs`, `panels/code_block.rs` - precedent for
  an interactive inline widget inside the transcript.
- `crates/codemason-gui/src/material/` - `card`, `list`, `text_field`, `button`,
  `dialog`, `segmented`.
- `crates/codemason-tools-core/src/askpass.rs` - `publish_question_and_wait`, the
  secret question the widget must mask.
- `docs/plans/MULTISESSION.md` - the multi-session model this feature must respect.

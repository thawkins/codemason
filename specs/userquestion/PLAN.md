# Implementation Plan: Inline Transcript Questions

**Spec:** [SPEC.md](SPEC.md) · **Test plan:** [TESTPLAN.md](TESTPLAN.md)

## Overview

The change retires the queued window-modal question and replaces it with a per-request
model drawn in the transcript. It is a deletion as much as an addition: the four
session-wide question slots, the key handler that intercepts every keystroke, and the
236-line modal all go. It splits into five layers:

1. **Per-request model (app-core).** `SessionView::question_queue`,
   `question_front`, `pending_question_input` and `question_selected_index` are
   replaced by `SessionView::questions: Vec<PendingQuestion>`, where each entry
   carries its own request data, draft, selection and first-shown instant. Nothing is
   designated "the front", so no slot is shared (FR-003, FR-031).
2. **Answer path (app-core).** One entry point per outcome,
   `App::answer_question(request_id, response) -> bool` and
   `App::dismiss_question(request_id) -> bool`, locating the request across
   `App::session` and `App::background`, publishing `Event::QuestionAnswered` with the
   request's own ids, removing it from its owner's list and moving it to
   `settled_questions`. The three key-driven publish sites in `input.rs`, the expiry
   poll and the GUI all call it, so there is exactly one place an answer can come from
   (FR-004, FR-007, FR-026).
3. **Keyboard and lock (app-core).** `question_key`, `question_options_key` and
   `question_free_text_key` are deleted along with the `question_key(app, key)` entry
   in `handle_key`'s precedence chain, so no question consumes a key at window scope
   (FR-016, FR-027). The question term leaves `App::is_input_locked`, so no question
   can report the prompt locked (NFR-003).
4. **Widget renderer (GUI).** A new `crates/codemason-gui/src/panels/question_widget.rs`
   drawing the pending block and the settled block from `codemason_gui::material`,
   wired into `panels/messages.rs::draw_blocks` with `BlockAction::Answer
   { request_id, response }` and `BlockAction::Dismiss { request_id }` applied in
   `apply_actions` (FR-001..FR-003, FR-006, FR-008..FR-020, FR-023, FR-024).
5. **Modal retirement (GUI).** `ActiveDialog::Question`, its `active`, `show` and
   `prepare` arms, `question::answer_field_id()` and `pub mod question` go, and
   `dialogs/question.rs` is deleted (FR-001, FR-015, FR-027).

Two targeted app-core fixes ride along, both of which the per-request model makes
cheap: `poll_question_expiry` becomes a sweep, because today it reads
`question_queue.front()` and settles at most one question per call, and a front
question with no options reaches `req.options.get(index) == None` and is popped with no
`QuestionAnswered` at all (FR-028, FR-031). And `QuestionRequest::expire_at_ms`
contradicts itself - documented as `None` for free-text and askpass, armed
unconditionally by `on_question_requested` - so the replacement states one rule.

## Milestones

| Milestone | Scope | Delivers | Tasks |
| --- | --- | --- | --- |
| M1 - Per-request model and answer path | app-core | New pending model, settled records, single answer entry point, key handler and lock removal, sweep expiry. The modal still draws from the new model, so the tree stays shippable. | T-001..T-008 |
| M2 - Widget rendering | GUI | Inline pending and settled renderers plus `BlockAction` routing. The modal is still present as a fallback during this milestone. | T-009..T-019 |
| M3 - Modal retirement | GUI | Delete `ActiveDialog::Question` and `dialogs/question.rs`, migrate the tests that asserted on the retired slots. This is the milestone that delivers the feature. | T-020..T-021 |
| M4 - Verification and docs | both | Automated coverage, the no-panic and cost passes, two-session manual verification, README/CHANGELOG notes. | T-022..T-027 |

Constraints carried from the spec and project rules:

- The retired slots are deleted, not deprecated; leaving `question_selected_index` or
  `pending_question_input` in place would preserve the bug the change removes.
- No new `unsafe`, no `unwrap`/`expect` on the answer path, `cargo fmt` after every
  Rust edit, `cargo clippy` clean.
- All new tests go in each crate's `tests/` directory and are registered in that
  crate's `tests/all.rs`; no new `#[cfg(test)]` module in library source.
- No new process-wide mutable state: per-question UI state lives in the owning
  `SessionView`, or in egui temporary memory keyed by `(session_id, request_id)`.

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Replace the four session-wide question slots with `SessionView::questions: Vec<PendingQuestion>` | FR-003, FR-031 | L | Critical | completed (2026-11-30T00:03:25Z) | — |
| T-002 | Add `SessionView::settled_questions` with a capped settled record list | FR-005, FR-030 | S | High | completed (2026-11-30T00:21:28Z) | T-001 |
| T-003 | Add `App::answer_question` / `App::dismiss_question` as the single answer entry point | FR-004, FR-007, FR-026 | M | Critical | completed (2026-11-30T00:43:49Z) | T-001 |
| T-004 | Delete `question_key`, `question_options_key`, `question_free_text_key` and the dispatch-chain call site | FR-016, FR-027 | M | Critical | completed (2026-11-30T01:52:53Z) | T-003 |
| T-005 | Replace `poll_question_expiry` with a sweep that publishes a dismissal for an optionless question | FR-028, FR-014, FR-031 | M | Critical | completed (2026-11-30T02:05:28Z) | T-003 |
| T-006 | Move the answer delay onto each pending question, deleting `note_question_front` and `question_answerable` | FR-003, FR-018 | M | High | completed (2026-11-30T01:11:01Z) | T-001 |
| T-007 | Drop the question term from `is_input_locked` and stop setting `awaiting question` | FR-016, NFR-003 | S | Critical | completed (2026-11-30T09:52:41Z) | T-004 |
| T-008 | State one deadline rule for `QuestionRequest::expire_at_ms` and correct `next_timer_due` | FR-019, FR-031 | S | Medium | completed (2026-11-30T10:31:52Z) | T-005 |
| T-009 | Add `TranscriptBlock::Question` and the settled-record variant to the block model | FR-002, FR-005 | M | Critical | completed (2026-11-30T01:28:27Z) | T-001 |
| T-010 | Append pending question blocks to the transcript view from the focused session's list | FR-001, FR-013, FR-022 | M | Critical | completed (2026-11-30T02:27:08Z) | T-009 |
| T-011 | Write the inline pending widget renderer from `material` components | FR-002, FR-003, FR-006, FR-019 | L | Critical | completed (2026-11-30T03:42:09Z) | T-010 |
| T-012 | Write the settled-record renderer | FR-005, FR-030 | S | High | completed (2026-11-30T11:58:40Z) | T-011 |
| T-013 | Add `BlockAction::Answer` / `BlockAction::Dismiss` and route them in `apply_actions` | FR-008, FR-009, FR-011 | M | Critical | completed (2026-11-30T12:26:15Z) | T-011, T-003 |
| T-014 | Implement double-click submit with per-request selection keyed by `(session_id, request_id)` | FR-010, NFR-002 | S | High | completed (2026-11-30T13:05:41Z) | T-011 |
| T-015 | Add the countdown and the answer-delay disabled state to the widget | FR-018, FR-019 | M | High | completed (2026-11-30T14:20:00Z) | T-011 |
| T-016 | Implement the free-text answer field with masking and no secret text in the settled record | FR-021, FR-023 | M | High | completed (2026-11-30T15:12:00Z) | T-011 |
| T-017 | Resolve the "recommended" default marker in the widget | FR-024 | S | Low | completed (2026-11-30T16:05:00Z) | T-011 |
| T-018 | Add Tab/Shift+Tab focus and Enter activation to the widget's controls | FR-023 | M | Medium | completed (2026-11-30T07:39:45Z) | T-011 |
| T-019 | Keep the widget reachable via the existing scroll-to-bottom control | FR-020 | S | Medium | completed (2026-11-30T11:12:40Z) | T-010 |
| T-020 | Delete `ActiveDialog::Question`, its router arms, `answer_field_id` and `dialogs/question.rs` | FR-001, FR-015, FR-027 | M | Critical | completed (2026-11-30T08:10:10Z) | T-013, T-007 |
| T-021 | Migrate the tests asserting on retired slots onto the per-request model | NFR-005 | L | High | completed (2026-11-30T09:14:02Z) | T-020 |
| T-022 | Automated coverage: widget rendering, idempotence, per-session confinement | NFR-005 | L | High | completed (2026-11-30T09:01:30Z) | T-012, T-014, T-020 |
| T-023 | Automated coverage: expiry both kinds, several pending expiring independently, cross-session attribution | NFR-005, FR-026, FR-028, FR-031 | M | High | completed (2026-11-30T09:59:02Z) | T-005, T-022 |
| T-024 | Verify no panics and no unchecked indexing on the answer path | NFR-004 | S | Medium | completed (2026-11-30T08:26:31Z) | T-013 |
| T-025 | Confirm render cost stays bounded by the focused session | NFR-001 | S | Medium | completed (2026-11-30T11:48:02Z) | T-010 |
| T-026 | Two-session manual verification pass against TESTPLAN.md | FR-013, FR-017, FR-025 | M | High | completed (2026-11-30T09:36:37Z) | T-020 |
| T-027 | Update README, CHANGELOG and the MULTISESSION-M1 S4 note | FR-001 | S | Low | completed (2026-11-30T10:03:57Z) | T-026 |
| T-028 | Close the asking message at the `AskUserQuestion` call so the settled record stays at the call | FR-013, FR-005 | S | High | completed (2026-12-01T02:15:28Z) | T-010 |

## Dependencies and ordering notes

- T-001 lands the model before anything reads it, so T-003, T-006 and T-009 have one
  shape to build against and the modal can keep drawing from the new list meanwhile.
- T-004 and T-007 must land together: deleting the key handler while
  `is_input_locked` still counts questions would leave the prompt locked with nothing
  to unlock it.
- T-005 depends on T-003 because the sweep publishes through the answer entry point; a
  sweep that popped entries itself would re-create the second answer path the spec
  forbids.
- T-020 depends on both T-013 (the widget must answer before the modal leaves) and
  T-007 (the prompt must be free before the only lock is removed).
- T-021 is deliberately after T-020: the retired slots still exist until T-020, so
  migrating tests earlier would mean migrating them twice.
- T-001 through T-009 are the "no visible change yet" phase; the modal keeps working,
  so the tree stays shippable at the end of every milestone.

## Risks

| Risk | Mitigation |
| --- | --- |
| The sweep settles several questions in one frame and a shared status write is clobbered. | T-005 settles each question independently and writes no session status; the sidebar's `Attention::Waiting` reads the pending list, so it clears only when the list empties. |
| Deleting the four slots breaks the twelve test files that assert on them. | T-021 is a listed task with its own milestone slot, and NFR-005 makes migration - not deletion - the acceptance bar. |
| A per-request `Instant` stamp per question is more state than one shared stamp. | It is the same amount of state moved out of the session and into the entry it describes, and it is what makes FR-003 and FR-031 satisfiable at all. |
| `expire_at_ms` contract change ripples into `next_timer_due`. | T-008 keeps both in one task and makes the timer read the minimum deadline across all pending questions rather than the front's. |
| The askpass prompt reaches the widget and prints a password in the settled record. | T-016 masks the field and records only that the question was answered, per FR-021. |
| The GUI answers a request that belongs to a background session using the focused session's id. | T-003 publishes with the request's own `session_id` and is the only publish site; T-023 asserts it. |

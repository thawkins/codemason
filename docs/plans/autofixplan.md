# AUTOFIXPLAN: Auto-fix deep-dive review and remediation

Feature ID: AUTOFIXPLAN
Title: Auto-fix (PR/MR binding, watcher, auto-merge, panel) - defects, UI gaps and antipatterns
Status: Proposed
Scope: `codemason-agent` (`autofix.rs`, `project/requests.rs`, `tool/autofix_add.rs`, `tool/autofix_status.rs`), `codemason-storage` (the `autofix_*` / `session_requests` region), `codemason-app-core` (`app/autofix.rs`, `autofix_panel.rs`, slash + window + housekeeping call sites), `codemason-gui` (`panels/autofix.rs`, `panels/sessions.rs`, `panels/status_bar.rs`, `panels/messages.rs`)
Builds on: [SESSIONMENU.md](SESSIONMENU.md) (spec `SESSIONMENU` FR-16..FR-28, SPEC.md 6.1c / 2959-3160)
Review date: 2026-02-14

Overview
--------
Auto-fix is now ~9 400 production lines plus ~5 500 test lines across five
crates: a per-process watcher task, a durable per-(session, commit, kind, item)
event ledger, a fail-closed "ready to merge" verdict over two forges, an
auto-merge path that mutates the user's repository, a slash command, two tools,
a dockable pane, a status-bar indicator and a session-row badge. It was built
incrementally over six milestones, and the reviews below found that the
*design* is mostly right - the SQL dedup guards, the fail-closed ready verdict
and the fork-branch refusal are genuinely well built - while the **edges** are
not: a failed merge is permanent, a merge is declared successful without
reading the response, malformed JSON reads as "all green", the watcher does not
exist outside the GUI, and the pane's every action is mouse-only.

Method
------
Four read-only audits run in parallel (watcher core; app-core + tools; GUI;
tests/spec alignment), then every Critical and High finding verified by hand
against the tree at `82112063`. Line numbers below are from that revision.
Nothing here is speculative: each item names the line it is about.

Severity definitions
--------------------
| Sev | Meaning |
| --- | --- |
| **S1** | Loses or corrupts user data, or mutates a repository on a false verdict. Fix before the next release. |
| **S2** | The feature does not do what SPEC.md says, or fails open on a security/liveness boundary. |
| **S3** | Wrong or unreachable UI, silent failure, convention drift, unbounded growth. |
| **S4** | Hygiene: duplication, function size, dead code, naming. |

Ground rules (hold for every task)
----------------------------------
- **One task per commit**, one behaviour per task. Every task names its
  verification; a task without a test is not done.
- **A test must fail without the fix.** Reproduce first, then fix, then show the
  test red before green. Never widen an existing assertion to make a change pass.
- **No weakening of the fail-closed contract.** SPEC.md 3038-3052 makes "unknown
  is never announced as mergeable" a hard rule; every fix below preserves or
  tightens it.
- **The single definitions stay single.** `AutofixBinding::is_watched`
  (`storage.rs:8023`) is the one watched-ness predicate; a fix that needs it
  calls it.
- **The SQL guard stays the gate.** Identity + on + not-paused are re-asserted
  inside the `BEGIN IMMEDIATE` write for every autofix mutation. Do not move a
  decision out of a transaction to make a fix simpler.
- **No new `unsafe`, no new `unwrap`/`expect` on a user path** (AGENTS-LANGUAGE).

---

## Progress

**M1 is complete** (M1.1-M1.11), verified with tests that each fail when the fix
is removed:

- M1.1 `autofix::start_headless_autofix` is called by `serve`, `run_headless`,
  `run_plain_interactive` and `run_prompt_command`; `#[must_use]`, `None` means
  no async runtime and the caller logs it. Test:
  `codemason-app-core/tests/test_autofix_headless.rs`.
- M1.2 `catch_unwind` + the `Scanning` RAII guard; M1.3 `delay_until_due` +
  `default_tick_budget` (both in `autofix.rs`).
- M1.4 the cap records the tripping items before pausing
  (`test_autofix_watcher_pauses_after_max_attempts`: a resume re-wakes nothing on
  the unchanged commit, a new failing run does).
- M1.5 per-binding backoff (`backoff_remaining`/`record_backoff`/`clear_backoff`)
  doubling to `MAX_BACKOFF` (1 h), honouring the forge's own wait, named in
  `problems`. For this the GitHub/GitLab clients now return
  `vcs_error::RateLimited { message, retry_after }` (data, not prose) and
  `FetchError::RateLimited` carries `retry_after`.
- M1.6 `REVIEW_REQUEST_BUDGET` shared across the thread list and each thread's
  comments; exhaustion is `ReviewThreads::default()` (unread).
- M1.7 `Storage::prune_autofix_history` + `storage.retention.autofix_days` (30) /
  `autofix_commits` (50), run from the startup retention pass.
- M1.8 `Storage::record_autofix_lifecycle_notice` (`kind = "closed"`, item = the
  head sha).
- M1.9 `requests::github_list_complete` reports truncation; readiness requires
  both review lists read to their end; every review state is named.
- M1.10/1.11 `Snapshot::not_ready_reason` is reported once per binding in
  `problems` (`cannot report ready - ...`), which is also how a GitLab project
  whose CI is optional explains itself; SPEC.md 5.6 and the Auto-fix section
  state that a cap pauses the whole binding and that the pause notice names the
  kind.

**M3 is complete** (M3.1-M3.3), verified with tests that each fail when the cap
is removed (both cap tests were run red by widening `MAX_PROMPT_BYTES` and
`MAX_QUOTED_ITEMS`: 83 029 bytes and forty quoted items, then green):

- M3.1 `MAX_PROMPT_BYTES` (16 KiB), `MAX_ITEM_BYTES` (2 KiB, cut with
  `... (cut)` on a character boundary) and `MAX_QUOTED_ITEMS` (20) bound
  `prompt`'s quote through `quote_details`, which spends the fixed text first
  and counts what it could not fit in one `- N more not quoted` line. Tests:
  `test_autofix_watcher_prompt_is_capped_and_says_what_it_left_out` (40 x
  65 536-char comments) and `test_autofix_watcher_prompt_quotes_at_most_twenty_items`
  (the count cap, which the byte budget alone does not exercise).
- M3.2 the guard rail is the second paragraph, before the title, the branch and
  every quoted item; the headline carries only the trigger and the request
  number, so no forge-chosen string precedes the instruction.
  `test_autofix_watcher_prompt_keeps_a_hostile_title_on_its_own_line` now
  asserts that order (its old assertion asserted the reverse, which was the
  defect), and `inline`/`quoted_branch` still keep the title and branch on their
  own single lines.
- M3.3 `test_autofix_watcher_hostile_request_text_stays_inside_its_quote` drives
  the whole path with a hostile title, a backtick branch and a review body that
  opens with `Auto-fix:` and repeats the guard rail, and asserts exactly one
  line opens an `Auto-fix: ` block (the property `split_autofix_prompt` keys on;
  it lives in `codemason-app-core`, which `codemason-agent` does not depend on,
  so the count is asserted directly).

**M4 is complete** (M4.1-M4.4), verified with tests that each fail when the
fix is removed:

- M4.1 `material::button::focusable_small_button` is the small button drawn
  with `Sense::click()` and the Material focus ring, and **Check now** uses
  it. Focus alone would have made the button share the window-wide `Enter`
  with the prompt, so the pane records its control in
  `panels::keyboard_owner` and `prompt::prepare` routes that frame as
  `Focus::Widget`. Tests:
  `test_material_focusable_small_button_takes_the_keyboard_and_presses_on_enter`
  and `test_autofix_panel_check_now_is_reachable_from_the_keyboard` (`Tab`
  walks over the button, `Shift+Tab` walks back, `Enter` starts the scan).
  Red with the button back on `Sense::CLICK`.
- M4.2 `card_menu` builds the card's menu itself, so `Shift+F10` on the
  focused card opens the same `Remove` item a right-click opens, anchored to
  the card (a pointer-anchored popup draws not at all with no pointer) and
  focused so `Enter` chooses it; the pane keeps the keyboard-opened state
  because the popup otherwise follows the click that opened it. Test:
  `test_autofix_panel_card_menu_opens_from_the_keyboard` - `Enter` asks,
  `Esc` cancels, nothing is unbound. Red with the key read as `F11`.
- M4.3 the card, the session row card's request rows and the transcript's
  wake-up row register with `keyboard_owner`; the wake-up row senses
  `Sense::click()` instead of `Sense::CLICK`, both rows that had no ring draw
  one, and the wake-up row reports `ui.is_enabled()` instead of `true`.
  `test_autofix_panel_card_opens_from_the_keyboard`,
  `test_autofix_row_opens_from_the_keyboard`,
  `test_autofix_row_shows_the_focus_ring_and_reports_its_ui` and
  `test_sessions_card_request_row_shows_the_focus_ring`; the two keyboard
  tests hold `/help` in the draft, so the transcript staying empty is what
  proves the press did not reach the App. Each was run red. One test,
  `test_autofix_row_reports_the_ui_it_is_drawn_in`, pins the disabled case
  without discriminating the `ui.is_enabled()` line, because accesskit takes
  the disabled flag from the response.
- M4.4 the wake-up row hands a cut headline to
  `material::feedback::plain_tooltip` when its galley reports itself elided
  (read before the painter takes the galley by value), and the header strips
  turn egui's own elided tooltip off in favour of the same helper. Tests:
  `test_autofix_row_tooltip_gives_a_cut_headline_back` and
  `test_autofix_panel_header_value_gives_the_whole_number_on_hover`, each
  counting the text in the accesskit tree once at rest and twice while
  hovered.

Two findings stand differently from their register entries:

- E-03's card was already activatable by `Enter` through egui's synthesised
  click; what was missing was the ownership record (without it the same
  `Enter` also submitted the prompt's draft) and the ring on the two rows
  that had none.
- The session row card itself still opens only while the pointer rests on the
  row (`panels/sessions.rs`), so its request rows cannot be Tabbed to without
  a pointer even though they are now focusable and ringed. Opening that card
  from keyboard focus belongs with M5's pane work, not with M4.

**M5 is done**: M5.1-M5.9 are complete. Each done
task is verified with a test that fails when the fix is removed, except where
noted:

- M5.1 the status bar's Auto-fix line gets a fixed slot (`slotted_item`,
  `autofix_slot_width`) measured from `Auto-fix: 12 watched, 4 paused`,
  because `Label::truncate()` alone elides to `available_width`, which in a
  wrapped row is the whole row: the line still wrapped (44 pt against 24 pt at
  520 pt). `App::autofix_status_line` falls back to
  `AutofixPanelView::session_summary` for the focused session, so Auto-fix on
  with nothing pending reads `Auto-fix: 2 watched` / `Auto-fix: paused`
  instead of nothing, and `refresh_autofix_panel` reads whether or not the
  panel is shown so that line is never reading a view only the panel kept
  fresh. Tests: `test_status_bar_autofix_line_never_grows_the_bar` (red with
  `item`), `test_status_bar_shows_a_watched_request_with_nothing_pending`,
  `test_autofix_panel_session_summary_*` and
  `test_autofix_status_line_prefers_the_wakeup_over_the_count`.
- M5.2 `pr_badge` decides paused before failing, so a request whose Auto-fix
  waits on the user is amber rather than red, and `session_fields` names
  "cannot land" whenever the newest request has a problem rather than only
  when the badge is red, so the row's card carries both facts. Test:
  `test_sessions_row_badge_puts_a_paused_binding_before_a_failing_one` (red on
  the old order: `left: Failing, right: Paused`).
- M5.3 **Check now** is disabled and reads `Checking...` while
  `App::autofix_scanning` reports a poll in flight, and the refusing branch
  says `no async runtime in this window` rather than `no watcher is running`.
  Tests: `test_autofix_panel_check_now_says_when_a_scan_is_running` (red) and
  `test_autofix_panel_check_now_names_the_real_cause_when_it_cannot_scan`,
  which asserts `check_now_status` directly: every window the kittest harness
  drives supplies a runtime, so the refusing branch cannot be reached from a
  frame.
- M5.4 the header keeps `STRIP_VALUE_MIN_WIDTH` (72 pt) for its value and
  elides the caption instead (`caption_room`), both with a hover; a section
  heading is one line with a hover; `cadence` omits the cap when it is
  unknown. Tests: `test_autofix_panel_cadence_omits_an_unknown_attempt_cap`
  and `test_autofix_panel_section_heading_stays_on_one_line` (both red), plus
  `test_autofix_panel_header_reserves_room_for_its_value` for the rule itself,
  which adds a guarantee that did not exist before.
- M5.5 the watcher header and **Check now** are drawn outside the scroll area,
  the body is placed once into a `PaneLayout` and drawn through
  `show_viewport`, and the empty state offers `/autofix on` as a Material chip
  that puts the command in the prompt (`EMPTY_ACTION`, as the Messages pane's
  starter actions do). `card_height` and the new `has_others_line` are the one
  rule the card's surface and its layout both use, so an entry is placed where
  it would have been drawn anyway. Tests:
  `test_autofix_panel_header_stays_at_the_top_while_the_list_scrolls` (red on
  the old order: `assertion left == right failed: the watcher strip stays where
  it was`), `test_autofix_panel_lays_out_only_the_cards_on_screen` (red: `200
  of 200 cards were laid out`) and
  `test_autofix_panel_empty_state_offers_its_one_action`.

- M5.6 a bindings read that failed now clears the rows (the read before it is
  no longer current), keeps the watcher's own state (its heartbeat is a
  different read) and draws a stated row,
  `AutofixPanelView::unreadable` + `READ_ERROR_TEXT`, instead of the old rows
  or the empty state's "nothing is watched". The status-bar summary is written
  when a wake-up fires, so `refresh_autofix_panel` now drops every summary
  whose binding is no longer on, open and unarchived
  (`forget_spent_autofix_summaries`): a request merged or closed by someone
  else, or a session archived, used to leave the bar reporting it until the
  session was rebound. Tests:
  `test_autofix_panel_states_a_read_it_could_not_make` (red with the error
  line removed: `left: "Nothing watched"`) and
  `test_autofix_status_summary_is_dropped_when_the_binding_stops_being_true`
  (red with the prune removed), plus the pane's own
  `test_autofix_panel_states_a_read_it_could_not_make`, which drives the
  unreadable view through a frame because a kittest window's storage cannot be
  made to fail a read.
- M5.7 the pane's scroll is one position again: it pushes `App`'s offset into
  the scroll area only when app-core moved it (the keyboard), and writes back
  where the area settled plus `content - viewport` as
  `App::autofix_scroll_max`, which is the bound `Ctrl+PageDown` uses. The
  row estimate (`text_lines().len() + 4`) stays only for a run with no window
  to measure the pane, where nothing scrolls anyway. Tests:
  `test_autofix_panel_scroll_keys_continue_from_the_wheel` (red without the
  write-back: `the pane measured itself as it drew`) and
  `test_autofix_panel_scroll_stops_at_the_pane_measured_bottom` (red with the
  estimate restored: `left: 47, right: 7`, which is the 20-request panel it
  used to walk past).
- M5.8 four things a list row said that a reader could not use: the row
  tooltip counted the reasons as well as naming them (E-11), the
  request-count column was sized from `"88"` and painted unclipped (E-12),
  `supporting_line` wrapped past `REQUEST_ENTRY_MAX_SUPPORTING_ROWS` (E-13),
  and the Auto-fix icon was drawn only while polling, in the window's accent
  (E-14). The count column is now measured from the widest count the list
  shows (`count_column`, `count_column_text`) and the number is painted into
  its own column (`count_room`), the supporting line stops at the documented
  rows with the rest counted in `SupportingLine::elided` and drawn as an
  ellipsis, and `autofix_colour` paints the icon for a paused binding too, in
  `primary` while polling and `tertiary` while paused, from
  `Sidebar::paused_requests`, which is filled from the same
  `autofix_bindings` read as `watched_requests`. Tests, one per assertion:
  `test_sessions_sidebar_details_name_why_without_counting_the_reasons`,
  `test_sessions_row_count_column_is_sized_from_the_widest_count` and
  `test_sessions_row_count_room_is_its_own_column`,
  `test_sessions_card_supporting_line_stops_at_the_rows_the_entry_has` (red:
  `rows: 3`, two labels and `elided: 0`) and
  `test_sessions_card_paused_request_keeps_the_autofix_icon`, plus
  `test_sessions_sidebar_caches_a_paused_binding_apart_from_a_watched_one`.
  The card test that asserts the icon is painted now looks for
  `m3.primary` rather than the old `palette.accent`.
- M5.9 the sidebar's request reads logged their failures and nothing else, and
  a request with no recorded problem reads as clean, so a failed read and a
  healthy request drew the same badge: a red one silently disappeared on the
  frame the read failed. Those two reads (`session_request_histories`,
  `request_problems`) now record that they were not made
  (`SidebarState::requests_unreadable`, cleared by the next read that works),
  and the row states that instead of a fact: `PrState::Unavailable` draws the
  count column as `?` in `palette.info`, and `request_landing` (which replaced
  `newest_request_problem`) makes the row's requests fact read
  `REQUESTS_UNAVAILABLE_TEXT` (`data unavailable`) rather than a number or
  `cannot land`. A session with no request keeps its quiet badge (nothing for a
  failed read to hide), and merged or paused still outrank it, because the
  reads that failed do not carry those facts and the user can act on them.
  Tests: `test_sessions_sidebar_notes_a_request_state_it_could_not_read`
  (red with the flag never set: `the row must not read a failed read as a
  healthy request`) drives a real failed read by renaming
  `session_request_history` out from under the query and restoring it, and
  `test_sessions_sidebar_says_when_the_request_state_could_not_be_read` (red
  with the unreadable branch returning `Clean`: `left: Active`) asserts the
  badge state, the `?` count, the colour and the row's words.

Three notes on the tests themselves:

- The bar test settles its frame before reading a height and allows half a row
  of slack: with the slot holding the width, the same two rows measured 44 pt
  and 47 pt from one run to the next. It fails at a whole extra row.
- A scroll area animates towards its new offset and asks for frames while it
  does, so `Harness::run` never settles after a wheel event; the two M5.5 tests
  that scroll step a fixed number of frames (`scroll_pages`) instead. They also
  read the *painted* position of a card rather than its accessibility node: a
  card scrolled out of view is dropped from the tree by the un-virtualised body
  as well, so the tree alone would have passed the scroll half of the pinned
  header test without the list having moved.
- Not caused by this work: `test_plugin_store_default_behavior`'s off-loop
  waits counted 500 x 10 ms and expired under a full workspace run; they wait
  to a 60 s deadline now.

The binding fixes that landed before M4 closed M2.1, M2.3-M2.7 and M0.6;
M7-M9 are still open.

**M6 is complete**: M6.1-M6.4 are complete, each with a test that fails when the
fix is removed:

- M6.1 the pane's row swatch, its header state colours and the status bar's
  Auto-fix line used the legacy semantic fields (`success`, `warning`, `muted`),
  which the M3 roles never reached, and a merged request was drawn in
  `ThemeColor::Categorical(4)` on the sidebar while its card's badge filled with
  `tertiary_container` - two colours for one state. Every one of those now names
  a role: `primary` while Auto-fix watches, `tertiary` while it waits on the
  reader, `on_surface_variant` once nothing watches (`row_colour`, the watcher
  strip, the `Requests` count), and the merged icon reads its colour from the
  badge it belongs to - `BadgeTone::TertiarySolid`, the `tertiary` role filled
  solid rather than shaded into a container - so the two cannot drift apart
  again. Tests: `test_sessions_sidebar_pr_badge_shares_its_merged_role_with_the_card_badge`
  (red with the icon on `tertiary_container`: `left: #1D343C right: #56C2D6`,
  and it runs over every built-in theme) and
  `test_autofix_panel_row_swatch_speaks_in_the_m3_state_roles`.
- M6.2 the card's inset was `space::MD` (the Material inset tightened by hand)
  and its status line, title line, supporting line and dot were the raw points
  18, 20, 16 and 8, so a window whose type is set larger drew the same 14 and 11
  point lines into rows sized for the scale as written. `CardGeometry` now
  measures every height from the fonts the card paints with - the inset is
  `material::card::padding()`, each line is its font's own row, the status line
  is never shorter than the badge that shares it - and the fonts themselves
  follow the window's body text style against the M3 body size, so
  `CARD_HEIGHT` became `card_max_height(ctx)` and the scroll unit is half of
  what it returns. Test: `test_autofix_panel_card_grows_with_the_text_size`
  (red with `type_scale` pinned to 1.0), which repeats the geometry assertion at
  twice the body size, next to the existing
  `test_autofix_panel_card_layout_keeps_the_mode_off_a_long_title`.
- M6.3 the header strip was hand-rolled from two `egui::Label`s and the pane
  reached for a plain label everywhere else it wanted a line of text, so the
  elision, the tooltip and the colours were restated at each site, and the
  card's cut-title tooltip came from egui's own tooltip. `material::strip` now
  owns that line - `strip()` for the named fact, `line()` for a heading or a
  count, `paragraph()` for what a pane says about itself - all of them through
  `plain_tooltip`, which the card uses too. The pane has no direct
  `egui::Label`, `ui.label` or `on_hover_text` left. Tests: the new
  `crates/codemason-gui/tests/test_material_strip.rs` (red with `caption_room`
  reserving nothing, and red with `line` wrapping: `not wrapped over 3 rows`),
  alongside the pane's own header tests.
- M6.4 the status bar stated Auto-fix's condition as a muted string in a fixed
  slot, in the body font, with nothing to do about it. It is a dense assist
  chip with the Auto-fix icon in a slot of the same width (measured by
  `chip_dense_width` from the chip's own geometry, so the room reserved is the
  room the chip takes), the whole line on hover, and a press that shows the
  pane - `UiCommand::AutofixPanel`, because a chip that looks pressable and does
  nothing is the button-that-lies this plan keeps removing. The rest of a short
  line's slot is filled with space, so the bar's rows still cost the same
  whatever the line says. Tests:
  `test_status_bar_autofix_state_is_a_chip_that_opens_the_pane` (red with a
  plain label: `left: Label right: Button`),
  `test_material_chip_capped_dense_chip_fits_the_room_it_is_given` (red with
  the padding left out of the measurement) and
  `test_ui_command_autofix_panel_shows_the_pane`, with M5.1's
  `test_status_bar_autofix_line_never_grows_the_bar` still green.

The Material conformance review also turned up one thing outside the plan:
`scripts/check-theme-literals.sh` was failing on `main`, because M5.1's slot
measurement used `Color32::PLACEHOLDER` - an egui marker rather than a colour,
but a literal the gate cannot tell apart. It measures with `TRANSPARENT` now
(what `badge_size` uses), fixed in its own commit.

**M7 is in progress**: M7.1, M7.2 and M7.3 are done.

- M7.1 the three places that read the database or ran a process on the thread
  the reader was waiting on:
  - the panel's refresh read the bindings, the heartbeat and one attempt count
    per request - 3N+2 queries on the connection the watcher writes through, so
    a contended write parks the reader for the storage busy timeout (30 s).
    `App::refresh_autofix_panel` now only starts a read (a plain thread, in
    `autofix_panel::read_panel`) and applies a finished one, and
    `has_pending_work` counts the slot, so the window wakes to apply it. Tests:
    `test_autofix_panel_refresh_does_not_query_on_the_calling_thread` and
    `test_autofix_panel_reading_counts_as_pending_work`, both red with the read
    put back inline. The thread that reads is named by the storage read hook
    (`set_autofix_bindings_read_hook`), which nothing in production installs.
  - the `autofix_status` tool ran the same 3N+2 queries inside its `async fn`;
    it awaits a `spawn_blocking` task now
    (`test_autofix_status_tool_reads_off_the_runtime_thread`, red inline, driven
    on a current-thread runtime where the query's thread *is* the runtime's).
  - `session_branch` ran `git symbolic-ref` on the command's thread for a
    session with no checkout record. `recorded_branch` is the record read, and
    `current_branch` runs only inside the bind and offer tasks
    (`test_autofix_status_does_not_read_the_checked_out_branch_itself`, red with
    the resolution put back: the reply names the branch).

  Three consequences fell out of the read landing a pass later, each fixed with
  its own test: a removed binding leaves the pane with the dialog that removed
  it (`AutofixPanelView::forget_session`), the status bar's Auto-fix slot is
  allocated before its chip is drawn instead of filled afterwards (an elided
  galley stops just inside its ceiling, so the cut line's item was a few points
  narrower and could push the next item onto a second row), and the idle-shell
  test settles the shell rather than asserting on its first frame. The same
  settle was needed in `test_pending_job_keeps_waking_and_its_result_lands_without_input`:
  it asserted an idle shell on the first frame too, and failed once in a full
  gate run (8274/8275) with the read still in flight. Verified by slowing
  `read_panel` to 300 ms - red without the settle, green with it.

- M7.2 the shared vocabulary of the four Auto-fix surfaces, each written once in
  `codemason-agent::autofix` (the crate the tool and app-core both depend on):
  - `TriggerKind::all()`. The attempt kinds were the panel's public
    `ATTEMPT_KINDS`, a private `KINDS` in the `autofix_status` tool and an
    inline `["ci", "conflict", "review"]` in `/autofix status`; the panel's
    `AutofixRow::attempts` now holds the kinds rather than their stored
    strings, so a count and its spelling cannot separate.
  - `request_label(kind, number)` - `PR #12`, `MR !5`, `request #12` for a forge
    this build does not know - replacing the panel's `request_label`, the tool's
    `label`, the watcher's own copy and `label_of`/`label_for` in `app/autofix.rs`.
    The watcher's copy said `#3` for an unknown forge where the pane said
    `request #3`; both say the latter now, which is what the pane's test already
    asserted.
  - `AutofixMode::of(enabled, paused)` with `word()` and `rank()`, moved out of
    the panel's view and re-exported from `autofix_panel` so the GUI keeps its
    import. Each surface keeps the sentence around the word (the status
    parenthetical, the menu's `(resume)`), which is why they may phrase it
    differently but can no longer disagree on the word.

  `tests/test_autofix_shared.rs` pins the three definitions: a kind dropped
  from `all()`, a bare `#3` for an unknown forge and any mode word other than
  `off` each fail it (all three red with that one line changed back). The panel,
  tool, `/autofix status` and session-menu text tests are unchanged.

- M7.3 the shared list reader and the shared predicates, now defined once in
  `codemason-agent::project::requests` and imported by `autofix`. M0.5's
  `?&per_page` construction is the first of these and is closed by the same
  change:
  - one paginated-list reader, `github_list` / `github_list_complete`, whose
    `page_url` picks the `?`/`&` separator so neither caller writes one.
    `autofix`'s two private copies are gone (they were wrappers around these),
    and its `gitlab_list` pages through the same `page_url`: a GitLab path
    ending in a caller-written `?` used to become
    `.../discussions?&per_page=100`, and a path that forgot it became
    `.../discussions&per_page=100` - a path segment rather than a query. The
    `PER_PAGE` constant lives in one place again.
  - one `github_conflicts` - `mergeable == false` or `mergeable_state ==
    "dirty"` - which the sidebar's red badge already read and `github_snapshot`
    re-spelled inline.
  - one `gitlab_conflicts`, and the watcher reads it too. `merge_status ==
    "cannot_be_merged"` (what an installation without `detailed_merge_status`
    reports) turned the badge red but never woke the session, so the request sat
    red and silent while Auto-fix "watched" it.
  - one `github_same_repo`, comparing the head and base repository **from the
    response** (by id, else by name) rather than the head against `origin`'s
    `owner/name`, and reading that name only when the response omits
    `base.repo`. A rename whose response carries no repository ids kept the
    repository's own request out of the branch count, and let `autofix_add`
    open a duplicate.
  - the API-error classifier was already single (`FetchError::from_api`, called
    from both modules); that item was checked rather than changed.

  Tests: `test_request_binding_github_ci_lists_page_with_one_query_string` pins
  the three GitHub list URLs it sends (`filter=latest&per_page=100&page=1`, then
  `per_page=100&page=1` for the suites and the statuses) - a wiremock
  `query_param` matcher cannot tell `?&` from `?`, so it asserts on
  `received_requests` - and
  `test_autofix_watcher_gitlab_legacy_merge_status_conflict_wakes` pins the
  legacy-spelling wake plus the `/discussions?per_page=100&page=1` query, and
  `test_request_binding_github_open_requests_after_a_rename_without_ids` the
  name fallback. All three are red with the shared definitions put back.

  Main landed part of this underneath it: the audit's car D made
  `github_conflicts`, `gitlab_conflicts` and `github_list` `pub(crate)` and
  pointed `github_ci_failed` at `github_list`, choosing the separator with
  `if path.contains('?')`. Merging that with this branch kept this branch's
  answer wherever the two met, because it is the wider one: the separator is
  chosen in `page_url` (so a path *ending* in `?` or `&` is not doubled
  either), `github_list` also reports whether the list was read to its end,
  and `github_same_repo` compares the response's head with its base. Two
  things came the other way and are kept: the merge-verdict check
  (`answer["merged"]` must be `true`, so a 200 refusing the merge cannot fall
  through to the branch delete) and the atomic
  `Storage::pause_autofix_if_current`. Recording the capped items and then
  pausing is the only order that works - `record_autofix_wakeup` re-checks the
  binding, and a paused binding is not current, so a record written after the
  pause stores nothing. The message names the attempt that tripped the cap,
  not the count the pause transaction recounts, because recording the items
  counts as one more wake-up.

## Findings register

### A. Data safety and fail-open verdicts (S1/S2)

| ID | Sev | Where | Defect | Impact |
| --- | --- | --- | --- | --- |
| A-01 | **S1** | `autofix.rs:1595-1599`, `storage.rs:3509-3568` | A failed merge (`Err(reason)`) keeps the claim taken at `autofix.rs:1538-1552`. The claim row is `(session_id, head_sha, 'ready', 'merge')` with no TTL; only `MergeOutcome::Cancelled` releases it (`autofix.rs:1555`). | One transient 5xx/405/timeout - or a process kill between claim and merge - retires that commit for Auto-merge **for ever**. No poll, tool or command can retry; the panel keeps saying "ready to merge". |
| A-02 | **S1** | `autofix.rs:1135-1138` (GitHub), `autofix.rs:1162-1172` (GitLab) | The merge response body is discarded. A `200 {"merged": false}` / `{"state": "opened"}` is reported as `MergeOutcome::Merged`, the session is told "merged by auto-merge", and the source branch is deleted. | Fail-open on the one path that writes to the user's repository: a branch deleted for a merge that never happened. |
| A-03 | **S2** | `autofix.rs:322-324`, `requests.rs:411-414`, `autofix.rs:333-336` | `body[key].as_array().cloned().unwrap_or_default()` makes a malformed response an empty list. An empty check list is "no failed check, nothing in flight", so `ready` then rests entirely on `mergeable_state`. | A shape change / proxy rewrite / partial GHE response can produce a "checks are green, ready to merge" notice for a repo whose checks are red - and with A-02, a merge. |
| A-04 | **S2** | `requests.rs:139-142`, `:1114-1116` | `fetch_request_counts` treats a short page as a complete answer, so a transient empty body stores **0 for every branch** and publishes `ProjectUpdated`. | One bad response erases the sidebar's PR counts (and therefore the red "cannot land" badges) until the next good poll. |
| A-05 | **S2** | `autofix.rs:1764-1791`, `:288-292`, `:1780` | The wake-up prompt has no size cap: `details.join` is unbounded and `comment_text` quotes every body in full (GitHub allows 65 536 chars, up to 100/page x 10 pages). `"{snap.title}"` is interpolated raw and `{snap.source_branch}` inside backticks. | A single review round can produce a multi-megabyte user message. A PR title containing `"` and a newline, or a branch name containing a backtick, escapes its delimiter and injects text **above** the "Never merge / never force-push" instruction. Anyone who can open a PR against the bound repo controls it, and the prompt is persisted to the transcript and the SSE stream. |

> Verified-correct and must stay that way: reviewer text *quoting* is
> blockquote-prefixed per line (`autofix.rs:290`) and `MessageOrigin::Autofix`
> skips `parse_refs` entirely (`session_ops.rs:1202-1206`), so `@path`/`@url`
> in a comment is never expanded. Fork-branch deletion is fail-closed on both
> forges (`autofix.rs:898-906`, `:1049-1050`). The ready verdict's
> unknown-reviewer and unreadable-thread paths fail closed
> (`autofix.rs:764-766`, `:887`).

### B. Watcher liveness and scheduling (S2/S3)

| ID | Sev | Where | Defect | Impact |
| --- | --- | --- | --- | --- |
| B-01 | **S2** | `startup.rs:85-93` -> only caller `gui/src/lib.rs:223` | `start_autofix_watcher` is reached only from `open_startup_session`, which only the GUI calls. `cdmn serve` (`src/main.rs:2231`) and `cdmn run` (`src/main.rs:1190`) build no `App`. | Auto-fix does not poll **at all** headless, in a product whose README says a bound request is watched. The pane honestly reports `never_started`, but nothing says why. |
| B-02 | **S2** | `autofix.rs:1336-1346`, `:1353-1358` | One detached task, no `catch_unwind`, no supervisor, handle discarded at `app/autofix.rs:540`. `tick` sets `polling = true` before `poll_all().await` and clears it after. | A panic in any poll kills the watcher permanently, leaving only a stale heartbeat. It also leaves `polling = true` for ever, so **Check now** silently stops notifying (`app/autofix.rs:571-577`). |
| B-03 | **S2** | `autofix.rs:1341-1345`, `:1361-1380`, `:1249-1257` | Next poll is scheduled from the *end* of the previous tick, so the real period is `tick + poll`. One tick is `bindings x (~10 HTTP calls + a log fetch per fresh item)`, strictly sequential, with no per-tick or per-binding budget. `is_live` uses `2*poll + 60` from the last *finished* tick. | A slow tick silently stretches every other binding's interval, and a legitimately long poll makes a live watcher report `stopped`. No `MissedTickBehavior`, no `Instant` catch-up. |
| B-04 | **S2** | `autofix.rs:1708-1719` | On the attempt cap the binding is paused and the fresh items are **never recorded**, so they stay fresh. `/autofix on` resets `autofix_resumed_at` (`storage.rs:2982-2991`), attempts return to 0, and the next tick wakes on the identical unchanged commit. | A permanently broken CI turns into an endless pause/resume loop, each resume burning a full attempt budget on work already done. |
| B-05 | **S3** | `autofix.rs:1708-1719` | The cap is checked per *kind* but pauses the whole **binding**. | A review-comment storm stops CI and conflict handling too; the amber "waiting on you" dot then hides a red CI. Documented as intent, but the consequence is not. |
| B-06 | **S2** | `autofix.rs:1425-1434` | No backoff anywhere. Every binding is re-polled on the same fixed cadence whatever the previous result; `RateLimited` lands in `problems` and changes nothing. | A forge outage costs `bindings x ~10` failing calls per interval for the duration, against a rate limit that is already refusing. |
| B-07 | **S3** | `autofix.rs:387-440`, `:490-566` | `github_review_threads` walks up to 10 thread pages and up to 9 comment pages per thread, with no global request budget. | One pathological PR can issue thousands of GraphQL calls in a single poll and exhaust the token. |
| B-08 | **S3** | `storage.rs:1131-1140`, `:1169-1180` | `autofix_events` and `session_request_history` have no prune. The only deletes are rebind (`:2462`), unbind (`:2909`), claim release (`:3618`) and session delete (`:2230`). | `DedupScope::HeadCommit` writes one row per failing item per commit; a long-lived binding on an active repo grows unbounded. |
| B-09 | **S3** | `autofix.rs:1453-1459`, `storage.rs:3181-3196` | The merged/closed notice is published with no `autofix_events` record, and `record_autofix_poll` matches identity but not state. | Two codemason processes on one DB both publish "auto-fix stopped". |
| B-10 | **S3** | `autofix.rs:806-856` | Review walking stops at `MAX_PAGES * PER_PAGE` = 1000 reviews, oldest first, and `_ => {}` swallows any state name it does not know. | An old `CHANGES_REQUESTED` beyond the cap cannot be counted; a bodyless "Request changes" with no inline comments then yields a false ready. |
| B-11 | **S3** | `autofix.rs:935`, `:968` | GitLab readiness requires `head_pipeline.sha` present **and** equal, and `pipeline_status == "success"`. | A project with no CI configured can never be ready, and an instance that omits `sha` can never be ready, so auto-merge never fires. Deliberate fail-closed, but it is an "auto-merge is silently impossible" hole that should at least be reported in `problems`. |

### C. App-core and tools correctness (S2/S3)

| ID | Sev | Where | Defect | Impact |
| --- | --- | --- | --- | --- |
| C-01 | **S2** | `app/autofix.rs:698`, `:781` | `handle_autofix_trigger` re-checks only `autofix_still_on` (enabled && !paused), never the **request identity**. | A rebind between the watcher's publish and the handler delivers the previous PR's prompt into the session. The SQL guard is right; the delivery path is not. |
| C-02 | **S3** | `app/autofix.rs:489-513` | Every `/autofix` failure goes to `self.status` only. No `From: /autofix …\n[err] <cause>` is appended, unlike every other slash arm (`slash.rs:539`, `newproj.rs:131`, `ui_command.rs:328`). | `/autofix bind nonsense` is a status line that expires in seconds; the failure is effectively silent. |
| C-03 | **S3** | `app/autofix.rs:446` | `Err(reason) => Ok(format!("Not bound ({reason})."))` converts a real failure (no credentials, no runtime, no project remote) into a **success**. | An unreachable forge is indistinguishable from "not bound". |
| C-04 | **S3** | `app/autofix.rs:165-178` -> `:361`, `:395`, `:593`, `:645`, `:782` | `session_request_of` returns `None` for both "not bound" and "the read failed" (logged at `warn`). | One unreadable query becomes "not bound" on five surfaces, including the Remove confirmation ("the binding changed"). Error-as-absence - ANTIPAT C4. |
| C-05 | **S3** | `app/autofix.rs:500-502`, `:496-499` | No `help` arm, so `/autofix help me` reports ``unknown subcommand `help` ``. `unbind`/`on`/`off` ignore trailing tokens, so `/autofix unbind now` silently unbinds. | Wrong help text on the one command that names it; silent acceptance of a typo. |
| C-06 | **S3** | `app/autofix.rs:86` | The URL repo check is `before.ends_with(&format!("/{repo}"))` - a suffix, not an equality. | `https://github.com/x/acme/app/pull/12` is accepted for repo `acme/app`, binding number 12 from a **different** repository. |
| C-07 | **S3** | `app/autofix.rs:805-839` | `autofix_lines` never sees `archived`, so `/autofix status` reports "Auto-fix: on" for an archived session. The panel (`autofix_panel.rs:319-321`) and the tool (`autofix_status.rs:85`) both report it. | Same binding, three answers, one of them wrong. |
| C-08 | **S3** | `app/autofix.rs:279-307`, `:136-142` | `/autofix bind <n>` on a merged/closed request reports plain success. `is_watched` requires `state == "open"` (`storage.rs:8023-8025`), so it will never be polled. | A binding that can never fire reads as success. `/autofix on` at `:605-609` already warns; `bind` does not. |
| C-09 | **S3** | `tool/autofix_add.rs:392-399` | `refuse_default_branch` is a no-op when `remote.default_branch` is `None`, though the doc at `:384-388` calls the refusal absolute. | The tool opens a request from trunk, binds it and turns Auto-fix on for the whole repository's CI - the case SPEC.md 644 says is refused before anything is pushed. |
| C-10 | **S3** | `tool/autofix_add.rs:175-181`, `:271-276`, `:428-430`, `:443-461` | A `rev-list` failure silently drops a base candidate; `ahead_of` returning `None` (missing ref **or** git error) skips the "nothing to merge" guard; the default body is `git(...).unwrap_or_default()`, i.e. `"Commits:\n\n"`. | Base inference degrades to the default branch with no word; a malformed body is sent to the forge. |
| C-11 | **S4** | `tool/autofix_add.rs:52-63` | `pick_base` breaks ties with `a.cmp(b)` (alphabetical) while the doc at `:43-44` says "the first name in order". | Doc/code mismatch: on a `main`/`zeta` tie the alphabetically-first wins regardless of which diverged. |
| C-12 | **S4** | `tool/autofix_add.rs:220-235` | `mark_gitlab_draft` misses `"Draft : x"` (space before the colon). | `"Draft: Draft : x"`. |
| C-13 | **S4** | `tool/autofix_add.rs:367` | The several-open refusal tells the caller to "bind one with `/autofix bind`". `/autofix` runs only for `MessageOrigin::User` (`session_ops.rs:3788`). | Advice the agent holding the error cannot act on. |
| C-14 | **S3** | `autofix_panel.rs:503-520` | The final sort key is `&a.label`, i.e. the string `"PR #10"` vs `"PR #9"`. | Within one project+mode, `#10` sorts before `#9`; `#2` after `#19`. |
| C-15 | **S3** | `autofix_panel.rs:343-370` | `watched_count`/`paused_count` are cached on the struct while `rows` is `pub`. | A caller (or test) that edits `rows` gets a heading that contradicts the cards. |
| C-16 | **S3** | `app/autofix.rs:904-911` | `autofix_panel_read_at` is stamped **before** the read, and the failure is logged at `debug!` (invisible at the default `info`). The same file logs the identical class at `warn!` (`:925`). | A failed panel read keeps stale rows on screen and delays recovery by a full `AUTOFIX_PANEL_REFRESH`. |
| C-17 | **S3** | `app/autofix.rs:590-611` | `set_session_autofix` sets `sidebar.dirty` but not `autofix_panel_read_at`, unlike `toggle_session_automerge` (`:655`) and `remove_autofix_binding` (`:373`). | Turning Auto-fix off leaves the row in the pane for up to 2 s. |
| C-18 | **S3** | `app/autofix.rs:915-929`, `autofix_status.rs:56-64`, `app/autofix.rs:829-832` | Three conventions for one unreadable attempt count: the panel renders `0`, the tool deliberately renders `null` ("0 is a claim it cannot check"), `/autofix status` renders `?`. | The panel says "no wake-ups fired" when the count is unknown. ANTIPAT C4. |
| C-19 | **S4** | `autofix_status.rs:121-122` vs `:287-288` | `watched_count` and `bound_count` are in the JSON metadata but `render` never prints them, contradicting the module's own contract that the text carries every advertised field. | Dead metadata. |
| C-20 | **S3** | `panels/autofix.rs:91-94` vs `autofix_panel.rs:480` | The tab count uses `sidebar.watched_requests` (open, unpaused) while the pane lists paused rows. | `Auto-fix (0)` with a visible card; two sessions on one request count once in the tab and twice as rows. |

### D. Antipatterns (S3/S4, per ANTIPAT.md)

| ID | Sev | Where | Antipattern | Impact |
| --- | --- | --- | --- | --- |
| D-01 | **S3** | `app/autofix.rs:895-929`, `:847`, `tool/autofix_status.rs:265-278` | Blocking rusqlite (BUSY_TIMEOUT 30 s) and `git symbolic-ref` on the UI/housekeeping thread every 2 s, and 3N+2 blocking queries inside `async fn`. | ANTIPAT M6. One contended write parks a tokio worker, or the draw thread, for up to 30 s. |
| D-02 | **S4** | `autofix_panel.rs:26`, `autofix_status.rs:22`, `app/autofix.rs:824` | The attempt kinds are defined three times; the public one is used by neither consumer. | A new kind has to be added in three places. |
| D-03 | **S4** | `app/autofix.rs:114-124`, `autofix_panel.rs:116-123`, `autofix_status.rs:25-32` | Three request-label implementations. | A new forge kind has to be added three times. |
| D-04 | **S4** | `autofix_panel.rs:53-59`, `autofix_status.rs:41-47`, `app/autofix.rs:810-814`, `session_menu.rs:351-355` | Four mode-word implementations; they already disagree (`off (/autofix on to turn it on)` vs `off`). | Drift, already present. |
| D-05 | **S4** | `requests.rs:400-422` vs `autofix.rs:309-332`; `requests.rs:311-313` vs `autofix.rs:747`; `requests.rs:498-506` vs `autofix.rs:898-906`; `requests.rs:87-96` vs `autofix.rs:271-279` | The paginated-list helper, `github_conflicts`, `github_same_repo` and the API-error classifier are each written twice. | The `github_get` copy builds `?&per_page=100` (it appends `&` unconditionally while both call sites at `requests.rs:368`, `:381` already end in `?`) - exactly the form the `autofix.rs` copy documents as forbidden. |
| D-06 | **S4** | `autofix.rs:619-894` (275), `:908-1052` (145), `:1403-1503` (100), `:1519-1607` (88), `:1683-1760` (78); `app/autofix.rs:689-776` (88); `tool/autofix_add.rs:403-512` (110); `tool/autofix_status.rs:128-223` (96) | Functions 78-275 lines. | Unreviewable; `github_snapshot` alone carries the whole GitHub verdict. |
| D-07 | **S4** | `requests.rs:786-792`, `:913-924` | `PullRequestCounts::interval` is used only from tests; the `NoBranches` path skips `reschedule`, so `next_allowed` stays in the past. | Dead production code, and a broken project re-reads the DB on every sweep for ever with no backoff. |
| D-08 | **S4** | `app/autofix.rs:716`, `:774` | The status string is cloned before the trigger body and written back after, for a non-focused session. | Clobbers any status the in-closure dispatch or the `on_notification` hook set. |
| D-09 | **S4** | `app/autofix.rs:793-800` | A background session is opened by `switch_to_session` then switching back; a failed restore propagates with the background session left focused. | Focus stolen from the user's session. |
| D-10 | **S4** | `app/autofix.rs:698` | The stale-trigger guard applies only to non-empty prompts. | A `paused`/`closed`/`ready` notice after a user unbind still writes `autofix_status` and marks the session unread. |
| D-11 | **S4** | `storage.rs:2826` | `bind_root` resolves `root_session_id` before the binding transaction. | A concurrent `parent_id` change binds the wrong session. Narrow, low impact. |
| D-12 | **S4** | `app/autofix.rs:512` | `/autofix status` (read-only) sets `sidebar.dirty`, forcing a full sidebar reload (7+ queries). | Cost per keystroke. |
| D-13 | **S4** | `storage.rs:1144-1152`; `autofix.rs:1705-1741` | The `claim_token` migration has no regression test (only `automerge` does), and `wake_for` decides the attempt count, pauses, then records in three separate statements. | The migration shipped broken under schema 15 once; the attempt decision can overshoot with two processes (two readers both see `max-1`). |

### E. GUI (S2/S3)

| ID | Sev | Where | Defect | Impact |
| --- | --- | --- | --- | --- |
| E-01 | **S2** | `panels/autofix.rs:231`, `material/button.rs:171` | **Check now** is a `material` small button, which allocates `Sense::CLICK` - explicitly not focusable (egui `sense.rs:56-63`). | The pane's one button cannot be reached by Tab or pressed from the keyboard. |
| E-02 | **S2** | `panels/autofix.rs:693-697` | **Remove** exists only behind `container_context_menu`, which needs `secondary_clicked()`. There is no `Shift+F10`/Apps-key path anywhere in the pane. | The pane's only mutating action is mouse-only. |
| E-03 | **S2** | `panels/autofix.rs:598-618`; `panels/sessions.rs:1725-1731`; `panels/messages.rs:2488-2504` | Request cards are focusable (`Sense::click`, focus ring at `:617`) and announced `Role::Link`, but nothing reads `Enter`/`Space`. The session card's request rows and the transcript's wake-up rows have the same shape; `messages.rs:2504` also hardcodes `enabled: true`. | A keyboard user can Tab to a card, see the ring, press Enter and nothing happens. |
| E-04 | **S2** | `panels/status_bar.rs:134-142`, `:586-593`, `:375-383` | `item()` has no `.truncate()` and the bar is `horizontal_wrapped`, so a long Auto-fix summary **wraps and grows the bar**, reflowing every chip. Separately, `app.autofix_status` is populated only by a trigger or a dropped wake-up (`app/autofix.rs:706`, `:743`), so with Auto-fix on and nothing pending the bar shows nothing at all. | Layout shift on a long summary; no at-a-glance Auto-fix state anywhere outside the pane. |
| E-05 | **S2** | `panels/sessions.rs:239-251`, `:415` | Precedence is Merged -> Failing -> Paused, and `PrState::Failing` maps to an empty state suffix. | A **paused** request with failing CI loses its amber "waiting on you" state, in the icon and in the tooltip: work blocked on the user reads as a plain CI failure. |
| E-06 | **S3** | `panels/autofix.rs:231`, `:252-258` | **Check now** has no busy or disabled state (the click is silently suppressed mid-scan, `app/autofix.rs:571-577`), and its failure text says "no watcher is running" for what is actually "no async runtime". | A second click looks identical to the first and does nothing; a failure names the wrong cause. |
| E-07 | **S3** | `panels/autofix.rs:139`, `:136`, `:300`, `:150-157` | Header values truncate with **no tooltip**, and the label is never elided (so at narrow widths the value truncates to nothing). `section_heading` wraps a long project name to 2+ lines. `cadence` prints `pauses after 0` when `max_attempts` is `None`. | Numbers lost unrecoverably; broken section rhythm; a wrong fact. |
| E-08 | **S3** | `panels/autofix.rs:722-724`, `:735`, `:739-749` | Plain `ScrollArea::vertical` (no `show_viewport`), so every card is laid out each frame; `header()` (and **Check now**) is *inside* the scroll area; the empty state is two instruction labels with no affordance. | No virtualisation; the watcher state and the only button scroll away; the empty pane offers no way to act. |
| E-09 | **S3** | `app/autofix.rs:905-911`, `:314`, `:371`, `:598` | Stale rows after a failed read (`debug!` only); the status-bar summary is cleared in exactly three places, so a wake-up summary persists indefinitely after it stops being true. | The pane and the bar can show facts that are no longer true, with no indication. |
| E-10 | **S3** | `panels/autofix.rs:712-727` + `app/input_handler.rs:1024-1066` | Wheel/scrollbar offset and `app.autofix_scroll_offset` are two independent positions reconciled only on "moved". The keyboard bound is `text_lines().len() + 4` while `SCROLL_UNIT = CARD_HEIGHT/2`. | After wheel-scrolling, the first Ctrl+PageDown jumps back; at the bottom the key appears dead for many presses. |
| E-11 | **S3** | `panels/sessions.rs:423-430` | `format!("({} cannot land: {})", labels.len(), …)` prints the **number of reasons**. | `"1 (2 cannot land: CI failed, merge conflict)"` reads as two requests failing. |
| E-12 | **S3** | `panels/sessions.rs:620-626` vs `:1258-1270` | The slot is sized from `"88"` (two digits) but the count is painted unclipped and unelided. | A three- or four-digit count spills into the adjacent backend-icon column. |
| E-13 | **S3** | `panels/sessions.rs:2053-2056` vs `:1910-1925` | `REQUEST_ENTRY_MAX_SUPPORTING_ROWS = 2` is a documented guarantee, but `supporting_line` keeps incrementing while labels do not fit. | With 2 reasons in a narrow column it reaches 3 rows, overflows `REQUEST_ENTRY_HEIGHT` (`:1391`) and overlaps the next row. |
| E-14 | **S3** | `panels/sessions.rs:1975-1986` | The `autorenew` Auto-fix icon is drawn only while `watched_requests` contains the key, so a **paused** request shows no Auto-fix icon in the card, and it uses `palette.accent` rather than `m3.primary`. | The one place the card could say "on, but waiting" says nothing. |
| E-15 | **S3** | `sessions_sidebar_state.rs:541-559`, `panels/sessions.rs:312-328` | Every sidebar cache read failure is `warn!`/`debug!` only, and `newest_request_problem` defaults to `RequestProblem::default()` (clean). | "The forge data could not be read" and "everything is healthy" render identically; a red badge silently disappears. |
| E-16 | **S4** | `panels/autofix.rs:110-120`, `:200-204`, `:237-247`; `panels/sessions.rs:486-488`; `panels/status_bar.rs:382`; `panels/autofix.rs:389-419`, `:687`, `:731-734` | Material-first violations: `row_colour` uses legacy `palette.success/warning/muted` instead of `palette.m3` roles; `merged_colour` returns `ThemeColor::Categorical(4)` while the card's merged badge is `BadgeTone::Tertiary` (**two different purples for "merged" in one window**); `CARD_INSET = space::MD` instead of `material::card::padding()`; `STATUS_HEIGHT/DOT_SIZE/TITLE_LINE/SUPPORT_LINE` are raw points rather than token-derived; `on_hover_text` instead of `material::feedback::plain_tooltip`; the status-bar summary is a bare muted string rather than a chip. | AGENTS.md "GUI Design: Material First"; theme/font-size changes can make `CARD_HEIGHT` stop matching its text. |
| E-17 | **S4** | `panels/messages.rs:2479-2485` | A cut wake-up headline has no hover text (only the accesskit name carries the full line). | Mouse users cannot read it. |

### F. Test coverage (see SPEC.md 2959-3160 for the contract)

Documented behaviour with **no** test, ranked by risk:

| ID | Gap | Why it matters |
| --- | --- | --- |
| F-01 | Auto-merge claim recovery after a process death between claim and forge call. | Pins bug **A-01** before it is "fixed"; without it a regression is invisible. |
| F-02 | `github_same_repo` fork detection: every GitHub fixture uses the same `head.repo.full_name`, so the "never delete a fork's branch" rule is untested on GitHub (only GitLab's is, `test_autofix_watcher.rs:1982`). | The one code path that deletes a user's branch. |
| F-03 | The merge response body being non-successful (**A-02**). | Both forges can return 200 without merging. |
| F-04 | A malformed / wrong-shaped list body (**A-03**) and a short page in `fetch_request_counts` (**A-04**). | The fail-open direction of the ready verdict. |
| F-05 | `Storage::autofix_watch_list`'s `s.archived_at IS NULL` (`storage.rs:3082`): no autofix test ever calls `archive_session`. | The SQL that decides what is polled. |
| F-06 | The app-level `/autofix on` path asserting the attempt reset and re-wake (`app-core/test_autofix.rs:314` checks only the flag and message). | Bug **B-04** lives exactly here. |
| F-07 | `autofix_status`'s `automerge` field (SPEC.md 3094 says the tool reports it; `render` has no such column). | Documented, absent. |
| F-08 | `action_required` suite exclusion, `timed_out` conclusion, commit status `error` state, `mergeable_state` `behind`/`blocked`/`unstable`/`unknown`, `detailed_merge_status` absent -> `merge_status` fallback. | Named in SPEC.md 3020-3035; none exercised through the watcher. |
| F-09 | `/autofix bind <n>` success path, and "`/autofix status` offers the branch's open requests when unbound". | Only the failure paths are tested. |
| F-10 | The `on_notification` hook firing with `CODEMASON_NOTIFICATION_KIND=autofix`. | Untested hook. |
| F-11 | `/autofix on` and Auto-merge-on waking the watcher. | Only `check_autofix_now` is covered. |
| F-12 | Log tail capped at 4 MiB, `MAX_PAGES = 10`, and the `?`/`&` separator (`github_list`). | SPEC.md 3004 calls the separator out explicitly. |
| F-13 | The paused-binding amber dot on the sidebar row. | SPEC.md 3136. |
| F-14 | The `AUTOFIX_PANEL_REFRESH` 2 s throttle doing no DB work on a second frame inside the window. | The whole reason the throttle exists. |
| F-15 | `claim_token` migration idempotence. | It shipped broken under 15 once. |

Weak tests to tighten: dead setup at `test_autofix_watcher.rs:395-399` (three mounts that assert nothing before two `reset()`s); `:1646` and `:1708` would pass on a page-1-only implementation; `app-core/test_autofix_panel.rs:481` (`<= content + 4`) and `:504` (`>= 40`, coupled to "2 rows per card") are slack bounds, not behaviour; `:519` only proves a type is nameable; `gui/.../test_autofix_panel_gui.rs:632` uses `MenuItem count == 1` as a proxy for "only Remove" and `:657` never checks that a right-click *off* the card opens nothing.

Test isolation: no repository writes (all four suites use `target/temp`), but `std::thread::sleep` is used as an ordering primitive at `test_autofix_watcher.rs:827` (2 ms, to make `autofix_resumed_at` sort after a recorded wake-up) and `app-core/test_autofix.rs:275` (5 ms, to order two sessions), and several 300 ms/100 ms and 50 ms fixed-delay races (`:1368`, `:1377`, `:1956`, `:1963`, `app-core/test_autofix.rs:560`, `:630`). The `checkout()` helpers never delete a stale directory first, so a leftover `.git` from a prior run is reused.

---

## Milestones

Priority order. M0 and M1 are release blockers; M2-M3 close the SPEC gaps;
M4-M6 make the UI reachable and honest; M7-M9 are hygiene and evidence.

### M0 - Stop the data-safety holes (S1)

**Exit criteria:** an auto-merge failure or crash can be retried; a merge is only
reported when the forge says it merged; a malformed response can never produce a
"ready to merge" verdict.

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M0.1 | A-01 | Give the merge claim a recovery path. Cheapest correct shape: on a *failed* merge, release the claim with the same token compare-and-delete `release_autofix_claim` already uses (`storage.rs:3615-3630`), so the next poll may try again; keep the "reported once" behaviour in `session_requests.last_trigger` so the user is not spammed. Add a stale-claim sweep for a crash: a `merge` row whose `fired_at` is older than one poll interval and whose head commit is still the request's head may be reclaimed. | `test_autofix_watcher.rs`: a failed merge, then a second poll with the forge now succeeding, merges on the second attempt (currently: never). `test_autofix_dedup.rs`: claim, simulate death, assert a later claim succeeds. |
| M0.2 | A-02 | Inspect the merge response. GitHub: `merged == true` required, else `MergeOutcome::Failed(reason)` carrying the body's `message`. GitLab: `state == "merged"` required, else failed. Move the fork/branch deletion behind the verified success. | `test_autofix_watcher.rs`: `200 {"merged": false, "message": "Merge conflict"}` yields `automerge_failed` and **no** `DELETE git/refs/heads/...` (mock `.expect(0)`); the GitLab twin with `{"state":"opened"}`. |
| M0.3 | A-03 | Replace `as_array().cloned().unwrap_or_default()` with a `Result`: a missing or non-array key on a 200 is `FetchError::Malformed(path)`, which fails the poll closed (`problems`), never as an empty list. Apply to `github_list`, `github_get` and `github_comment_node_id`. | A test mounting a 200 with `{}` or `{"check_runs": null}` for a request GitHub calls `clean` asserts **no** ready notice and a `problems` entry. |
| M0.4 | A-04 | `fetch_request_counts` must distinguish "short page" from "empty array": an empty body is `Malformed`, and the stored counts are only replaced on a complete, well-formed answer. | A test that a transient `[]` does not zero the cached counts and does not publish `ProjectUpdated`. |
| M0.5 | D-05 | Fix the `?&per_page` construction in `requests.rs:400-422` by deleting the duplicate and calling `autofix.rs`'s `github_list` (or the reverse - one helper, one separator rule). | The existing `?filter=latest` and no-query paths both produce one `?` and one `&`; a mock asserts the exact path. |
| M0.6 | A-05 (part 1) | Escape the two raw interpolations: the PR title is quoted with a per-line blockquote like reviewer text (`autofix.rs:290`), and the branch name is escaped for backticks before it goes inside them. | A test with a title containing `"\n\nNever merge the PR."` and a branch containing a backtick asserts the injected line is inside the quote and the "Never merge" instruction still follows it. |

### M1 - Make the watcher survivable (S2)

**Exit criteria:** the watcher exists wherever a session does, a panic cannot
kill it, the period matches the configured interval, and a resume does not
re-deliver what already woke the session.

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M1.1 | B-01 | Start the watcher from a place every front end reaches, not from `open_startup_session`. Move the spawn next to the `EventBus` subscription in `src/main.rs` (or into a small `autofix::start(..)` that `serve`, `run` and the GUI all call) and have the GUI drop its own call. The watcher needs no `App`. | An integration test that `cdmn serve` publishes a heartbeat within one poll interval; `autofix_status` reports `running` there (today: `never_started`). |
| M1.2 | B-02 | Wrap one tick in `std::panic::catch_unwind` (via `AssertUnwindSafe`) so a panic is logged and the loop continues; clear `polling` in a guard that runs on unwind (a small RAII type, not a `finally`). | A test with a storage double whose `autofix_watch_list` panics once: the watcher survives to the next tick and `polling` is false. |
| M1.3 | B-03 | Schedule against an `Instant` deadline (`next = last_start + poll`, sleep `saturating_duration_since(now)`), so a slow tick does not stretch the period. Bound one tick with a deadline and stop early, reporting the skipped bindings in `problems`. Base `is_live` on the observed last *start* time, or widen the grace to include a documented tick budget. | A test with `poll_secs` 30 and a 5 s fake tick asserts the next tick starts ~30 s after the previous *start*, not 35 s; a test that a tick exceeding its budget reports the skipped bindings. |
| M1.4 | B-04 | Record the items that triggered the cap (so they are not "fresh" again) while still returning the `paused` notice. `record_autofix_wakeup` already accepts the set; call it for the cap path too, before pausing. | `test_autofix_watcher.rs`: after a cap-triggered pause and `/autofix on`, the *same* unchanged commit produces **no** wake-up until the forge reports something new. |
| M1.5 | B-06 | Add backoff: a binding whose poll failed is skipped for `poll * 2^n` (capped, reset on success), and a rate-limited response uses the forge's `Retry-After`/`X-RateLimit-Reset` when present. Report the deferral in `problems`. | A test that two consecutive 500s produce 1 poll, then zero polls for the backoff window, then a poll, and that a 429 with `Retry-After: 120` is not retried before it. |
| M1.6 | B-07 | Put a per-poll request budget on `github_review_threads` (threads + comment pages), and report a budget-exhausted walk as unread (`known: false`) rather than as complete. | A test with a thread list of 10 pages where the budget runs out mid-walk asserts `ready: false`. |
| M1.7 | B-08 | Add a prune for `autofix_events` and `session_request_history`: drop event rows older than N days (config, default 30) or beyond the newest K commits per binding; drop history rows for requests the forge reports closed and that no binding references. Run it from the same housekeeping pass that already prunes messages. | A test that a 60-day-old `autofix_events` row is gone after a prune, that a rebind still keeps the current binding's rows, and that pruning history does not remove a live binding. |
| M1.8 | B-09 | Make the merged/closed notice idempotent: record it as an `autofix_events` row (`kind = "closed"`, item = the head sha) so two processes publish once. | Two watchers over one DB publish exactly one `closed` notice. |
| M1.9 | B-10 | Either raise the review-walk cap and record truncation as "unread" (fail closed), or document the cap and treat a truncated walk as not-ready. Name the review states explicitly instead of `_ => {}`. | A test with 1001 reviews where the last is `CHANGES_REQUESTED` asserts `ready: false`. |
| M1.10 | B-11 | Surface "GitLab cannot report ready without a head pipeline for this commit" in `problems` (once per binding, not per poll) so an unmergeable-by-design project says why. | `autofix_status` and the panel header show the problem. |
| M1.11 | B-05 | Document, in SPEC.md and the pausing notice, that a cap pauses the whole binding; consider naming the kind that tripped it in the notice text. | Notice text names the kind; SPEC.md matches. |

### M2 - App-core correctness (S2/S3)

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M2.1 | C-01 | Carry the request identity in `Event::AutofixTrigger` (or re-read the binding in the handler) and refuse a prompt whose identity no longer matches. | A test that binds A, publishes A's trigger, rebinds to B, then handles: no prompt reaches the session. |
| M2.2 | C-02, C-03 | Route every `/autofix` failure through the same `[err]` transcript path the other arms use (`From: /autofix <sub>\n[err] <cause>`), and stop converting `Err` into `Ok("Not bound (…).")`. | `app-core/test_autofix.rs`: a bind against a repo with no credentials appends an `[err]` line naming the cause. |
| M2.3 | C-04 | Split `session_request_of` into a `Result<Option<SessionRequest>>` so "not bound" and "read failed" stop being the same answer; report the error at all five call sites. | A storage double whose read fails makes the Remove flow say "the binding could not be read", not "not bound". |
| M2.4 | C-05 | Add the `help` arm, reject trailing tokens on `unbind`/`on`/`off` (or document them), and make `/autofix help me` print help. | Tests for `help`, `help me`, `unbind now`, `on please`. |
| M2.5 | C-06 | Make the URL repo check an equality on the last `/{owner}/{repo}` segments, not a suffix. | A test that `https://github.com/x/acme/app/pull/12` is refused for repo `acme/app`. |
| M2.6 | C-07 | Thread `archived` into `autofix_lines` so `/autofix status` agrees with the panel and the tool. | Three surfaces, one string, one test. |
| M2.7 | C-08 | Warn on `bind` when the request is not `open`, in the same words `/autofix on` uses. | A test binding a merged request asserts the warning. |
| M2.8 | C-09 | Make `refuse_default_branch` fail closed: an unknown default branch is a refusal naming what could not be determined. | A test with a remote whose default branch is unknown asserts nothing is pushed. |
| M2.9 | C-10 | `rev-list`/`ahead_of` failures become logged, reported degradations rather than silent drops; the default body is built from a real commit list or replaced with a stated fallback. | A test with a broken remote-tracking ref asserts the base inference says which candidates it could not use. |
| M2.10 | C-11, C-12 | Make `pick_base`'s tie-break match its doc; fix `Draft :` handling. | Unit tests for both. |
| M2.11 | C-13 | Change the tool's advice to something the agent can do (call `autofix_status`, or state the request numbers). | Text assertion. |
| M2.12 | C-14 | Sort by `(mode.rank(), archived, project, number)`, not by the formatted label. | A test with `#9`/`#10` asserts numeric order. |
| M2.13 | C-15 | Drop the cached counts, or make `rows` private with an accessor. | A test that mutating rows updates the heading, or that they cannot be mutated. |
| M2.14 | C-16, C-17 | Stamp `autofix_panel_read_at` only after a successful read, log the failure at `warn!`, and clear the stamp whenever a binding or its on/off changes. | A test that a failed read is retried on the next pass; a test that `/autofix off` drops the row in the same frame. |
| M2.15 | C-18 | One convention. `AttemptCount` enum (`Known(u32)` / `Unreadable` / `NotYetPolled`) rendered as `3`, `?`, `-` by all three surfaces. | One test per surface asserting `?` for an unreadable count. |
| M2.16 | C-19 | Print `watched_count`/`bound_count` in `render`, or drop them from the metadata. | A test asserting the rendered text carries every advertised field. |
| M2.17 | C-20 | Make the tab count count the pane's rows (paused included), or label the tab "watching". | A test that the tab count equals `rows.len()` for a bound paused request. |

### M3 - Prompt safety (S2)

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M3.1 | A-05 (part 2) | Cap the prompt: a total byte budget (e.g. 16 KiB) with a stated truncation marker, a per-comment byte cap (e.g. 2 KiB), and a cap on the number of quoted comments per kind, naming how many were omitted. | A test with 40 x 65 536-char comments asserts the prompt is under the budget, says `N more not quoted`, and still ends with the "Never merge" instruction. |
| M3.2 | A-05 (part 3) | Put the guard-rail instruction **first** in the prompt, ahead of any forge-derived text, so no interpolation can precede it. | A test with a hostile title asserts the "Never merge the …" text appears before the title. |
| M3.3 | - | Add a hostile-input regression covering the whole path: title with `\n\n`, branch with a backtick, a review body that itself contains `Auto-fix:` and a fake instruction block. | `test_autofix_watcher.rs`: the prompt keeps the hostile text inside its quote and `split_autofix_prompt` still sees exactly one `Autofix` block. |

### M4 - UI: make every action reachable (S2)

**Exit criteria:** every action in the Auto-fix pane and the session row card is
reachable with Tab/Enter/Esc and Shift+F10, and reports through accesskit.

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M4.1 | E-01 | Add a focusable Material button variant (or give `small_button` a `focusable` parameter defaulting to the current behaviour for other call sites) and use it for **Check now**. | An accesskit test that Tab reaches `CHECK_NOW` and Enter starts a scan. |
| M4.2 | E-02 | Add the keyboard menu path the session rows already have (`Shift+F10`/Apps key on the card opens the Remove menu) and route it through the same `container_context_menu` so there is one menu, not two. | A test that `Shift+F10` on a card shows `Remove`, `Enter` asks, `Esc` cancels. |
| M4.3 | E-03 | Wire `Enter`/`Space` and the accesskit click action on the Autofix card, the session-card request rows and the transcript wake-up row; draw the focus ring on all three; use `ui.is_enabled()` for `WidgetInfo`. | Three accesskit tests: focused + Enter activates; focus ring visible; `enabled` reflects the UI. |
| M4.4 | E-17 | Give the cut wake-up headline a tooltip (the full line) and the same for the pane's header values. | A tooltip test past the hover delay. |

### M5 - UI: layout and state honesty (S3)

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M5.1 | E-04 | Give the status bar's Auto-fix item `.truncate()` (matching `status_line_ui`) so it can never reflow the bar, and add an idle state: `Auto-fix: 2 watched` / `paused` / nothing when nothing is bound, sourced from the panel view rather than from the last trigger. | A layout test at a narrow width asserting the bar's height is unchanged with a long summary; a test that a watched binding with no pending item still shows a summary. |
| M5.2 | E-05 | Fix the precedence so a paused binding outranks a failing one (paused is "waiting on you"), and keep the failing detail in the tooltip. | A test with paused + failing asserts the amber state and a tooltip naming both facts. |
| M5.3 | E-06 | Add a busy state to **Check now** (`add_enabled_ui(!scanning)` plus a spinner or "Checking…" label), and fix the failure text to name the real cause. | A test that the button is disabled and the label changes while `polling` is true. |
| M5.4 | E-07 | Elide the header label with a minimum reserved width for the value, add tooltips to both, cap `section_heading` to one line with an ellipsis, and make `cadence` say `pauses after 3` only when the cap is known (omit the clause otherwise). | Tests for the narrow-width case and for `cadence` with `max_attempts: None`. |
| M5.5 | E-08 | Pin the header (watcher state + **Check now**) outside the scroll area; virtualise the card list with `show_viewport` the way `sessions.rs:2170` does; give the empty state a Material action (a `Check now`, or a chip explaining `/autofix on`). | A test that the header stays at the top while the list scrolls; a test that 200 cards lay out only the visible ones; the empty state has a button or a chip. |
| M5.6 | E-09 | Draw a stated "could not read the bindings" row when the panel read fails, and clear `autofix_status` when the fact behind it is no longer true (bind, rebind, merge, close, archive). | A test that a failed read shows an error row; a test that archiving the last binding clears the status-bar summary. |
| M5.7 | E-10 | Make the keyboard scroll the single source of truth: read the scroll area's actual offset after the user scrolls and store it, and bound the offset by the real content height rather than `text_lines().len() + 4`. | A test that wheel-scroll then `Ctrl+PageDown` moves from where the wheel left it, and that the key stops at the bottom. |
| M5.8 | E-11, E-12, E-13, E-14 | Name the reasons without the count; elide the request number when the slot cannot hold it (and size the slot from the actual widest count in the set); clamp `supporting_line` to the documented 2 rows with an ellipsis; draw the Auto-fix icon for paused bindings in `m3` terms. | Four tests, one per assertion. |
| M5.9 | E-15 | Make an unreadable sidebar cache render as "data unavailable", distinct from "clean". | A test with a failing cache read asserts the badge/state says so. |

### M6 - Material conformance (S4)

**Done** - see Progress for what each task changed and the test that pins it.

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M6.1 | E-16 | Move `row_colour`, the header state colours and the status-bar summary onto `palette.m3` roles, and make `merged_colour` and the merged badge resolve to **one** role. | A test asserting the sidebar icon and the card badge share a colour for a merged request. |
| M6.2 | E-16 | Derive the card's geometry from `material::card::padding()` and the M3 text scale instead of `CARD_INSET = space::MD` and four raw point constants, so `CARD_HEIGHT` grows with the theme. | The existing geometry test at `test_autofix_panel_gui.rs:318` still passes, and passes again at a larger text size. |
| M6.3 | E-16 | Replace the header-strip hand-rolling with the `material` row model (or add `material::strip` with a test, per "if a screen needs a component the module lacks, add it"), and use `material::feedback::plain_tooltip`. | The pane's only direct `egui::Label`/`on_hover_text` uses are gone; the new component has a test. |
| M6.4 | E-16 | Render the status-bar Auto-fix state as an assist chip rather than a bare muted string. | A test naming the chip. |

### M7 - Antipattern cleanup (S3/S4)

| Task | Finding | Work | Verification |
| --- | --- | --- | --- |
| M7.1 | D-01 | Move the panel's refresh queries, the `autofix_status` tool's queries and `session_branch`'s `git symbolic-ref` off the UI thread / out of `async fn` (`spawn_blocking`, or the existing read-model pattern the sidebar uses). | A test that the panel refresh does not run rusqlite on the draw thread (instrument the storage double), and that `/autofix status` does not block the runtime. |
| M7.2 | D-02, D-03, D-04 | One `TriggerKind::all()`, one `request_label(kind, number)`, one `AutofixMode::word()`, each used by all four surfaces. | The existing text tests keep passing; the four call sites import the one definition. |
| M7.3 | D-05 | One paginated-list helper, one `github_conflicts`, one `github_same_repo`, one API-error classifier, in one module both call sites use. | M0.5's test plus a unit test per shared helper. |
| M7.4 | D-06 | Split `github_snapshot` (275 lines) into `checks`, `conflicts`, `review` and `readiness` with a thin orchestrator, and split `gitlab_snapshot`, `check`, `handle_autofix_trigger`, `open_new` and `render` to under 60 lines. | Behaviour-preserving: the whole M0-M5 test set stays green with no assertion changes. |
| M7.5 | D-07, D-08, D-09, D-10, D-11, D-12, D-13 | Remove or `#[cfg(test)]`-gate `PullRequestCounts::interval`; `reschedule` on the `NoBranches` path; stop restoring a stale `app.status`; restore focus on failure (or open the session without a focus round-trip); apply the stale-trigger guard to notices too; drop the unconditional `sidebar.dirty` on `status`; add the `claim_token` migration test and move the attempt decision into one transaction with the record. | One test per item; the attempt decision has a two-process test asserting the cap is not overshot. |

### M8 - Test evidence (see F-01..F-15)

| Task | Gap | Work |
| --- | --- | --- |
| M8.1 | F-01, F-03, F-04 | Claim-crash recovery, non-successful merge body, malformed list body, short `fetch_request_counts` page. |
| M8.2 | F-02 | GitHub fork fixture (differing `head.repo.id`/`full_name`) asserting no ref delete, in the `expect(0)` style of `test_autofix_watcher.rs:1847`. |
| M8.3 | F-05, F-06 | `archive_session` removes a binding from `autofix_watch_list`; the app-level `/autofix on` asserts the attempt reset **and** a re-wake. |
| M8.4 | F-08 | `action_required` suite, `timed_out` conclusion, status `error`, `mergeable_state` `behind`/`blocked`/`unstable`/`unknown`/`draft`, `detailed_merge_status` absent fallback. |
| M8.5 | F-07, F-09, F-10, F-11, F-12, F-13, F-14, F-15 | The remainder, one test each; F-07 also fixes the missing `automerge` column. |
| M8.6 | weak tests | Delete the dead setup at `test_autofix_watcher.rs:395-399`; strengthen `:1646`/`:1708` with the answer on a page beyond the first; replace the slack bounds at `app-core/test_autofix_panel.rs:481`/`:504` with exact expectations; add the negative case to the GUI right-click test; drop `:519`. |
| M8.7 | isolation | Replace the two `std::thread::sleep` orderings (`test_autofix_watcher.rs:827`, `app-core/test_autofix.rs:275`) with a clock the test controls or a write that is provably after, and the 50 ms/100 ms fixed-delay races with the existing heartbeat condition-wait pattern. Make the `checkout()` helpers start from a clean directory. |

### M9 - Documentation and SPEC alignment

| Task | Work |
| --- | --- |
| M9.1 | SPEC.md: state that the watcher runs in every front end (M1.1), that a failed merge is retried once the claim is released (M0.1), that the merge body is verified (M0.2), that a malformed response is a problem and not an empty list (M0.3), the prompt's byte budget (M3.1) and the cap-pauses-the-binding consequence (M1.11). |
| M9.2 | SPEC.md 3094: `autofix_status` reports `automerge` (M8.5 fixes the column). |
| M9.3 | `docs/howtos/slashcommands/`: `/autofix` errors now appear as `[err]` in the transcript, and `help` works (M2.2, M2.4). |
| M9.4 | CHANGELOG.md: one entry per milestone as it lands, stating the cause of each bug, not only the fix. |

---

## Sequencing

```
M0 (S1)  ->  M1 (S2)  ->  M2 (S2/S3)  ->  M3  ->  M4  ->  M5  ->  M6  ->  M7  ->  M8  ->  M9
                                        ^                  ^
                                        |                  |
                             M8's tests for M0-M3 land     M7.4 splits the functions
                             with those milestones,        last, after the behaviour
                             not at the end                 is pinned
```

M8's per-finding tests belong with the milestone that fixes them; the table above
is the checklist, not the schedule. M7.4's refactor is deliberately last among
the code changes so the behaviour is pinned before the code moves.

## Out of scope

- Batching polls per repository or adding ETag/conditional requests (SPEC.md
  3158 states polling is per request and unbatched; that is a design decision,
  not a defect).
- Cross-process delivery: accounting is durable and global, delivery is
  per-process by design (`EventBus` has no replay). M1.1 makes the watcher exist
  headless; it does not add a cross-window prompt handoff.
- TUI. The current tree has no `codemason-tui`; the pane work here is the GUI's.

## Verification

Every milestone closes on the workspace gates, not only its own tests:

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo nextest run -p codemason-agent -p codemason-storage -p codemason-app-core -p codemason-gui
cargo test --doc
scripts/check-security-unwraps.sh
scripts/check-silent-errors.sh
scripts/check-dead-code-reasons.sh
scripts/check-inline-tests.sh
scripts/check-theme-literals.sh
```

`scripts/check-theme-literals.sh` is the gate for M6: it exists to catch a
colour literal where a theme role belongs, and M6.1/M6.2 are exactly that class
of change.

## Finding count

| Sev | Count | Milestones |
| --- | --- | --- |
| S1 | 2 | M0 |
| S2 | 14 | M0, M1, M2, M3, M4, M5 |
| S3 | 26 | M1, M2, M5, M7 |
| S4 | 14 | M2, M4, M6, M7 |
| Test gaps | 15 | M8 |

## The five that matter most

If only five tasks are taken: **M0.1** (a failed merge is permanent), **M0.2**
(a merge is declared without reading the response), **M0.3** (malformed JSON is
"all green"), **M1.1** (no watcher outside the GUI) and **M4.1**/**M4.2** (the
pane's only button and only mutating action are mouse-only). Those are, in
order: data loss, a false report on an irreversible action, a fail-open verdict,
a feature that does not run where it says it does, and a UI that cannot be used
without a mouse.

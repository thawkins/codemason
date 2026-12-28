# Session Map Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A tab that tears off into its own window and shows all active sessions, their agents and pull requests as an animated map, with a jump to whatever waits for a person.

**Architecture:** app-core builds a plain snapshot (`session_map::Snapshot`) from what the sidebar already caches, at the chosen rate. The GUI lays the snapshot out with a pure function and draws it in an `egui::Scene`. The pane is one more `PaneId`, so docking and tearing off come from the existing panel windows.

**Tech Stack:** Rust 2024, egui/eframe 0.37 fork, craft-ui docking, SQLite through `codemason-storage`, egui_kittest, cargo nextest.

**Spec:** [`docs/superpowers/specs/2026-12-26-session-map-design.md`](../specs/2026-12-26-session-map-design.md)

## Two pull requests

| Pull request | Tasks | Condition |
| --- | --- | --- |
| A: the map | 1 to 7 | None. Merge `main` before Task 6, which touches files that the session windows work also changes |
| B: the jump | 8 and 9 | Tasks 5 to 10 of `2026-12-25-session-windows.md` are in `main`. Until then: stop after Task 7 |

## Global Constraints

- Update rates: 1, 2, 5, 10, 30 seconds; 2 is the default. Stored under the setting `session_map_update_secs`.
- Texts, exactly: `Session map`, `Update every`, `Fit`, `Pause`, `Resume`, `Paused`, `Working N`, `Needs you N`, `Waiting for Auto-fix N`, `Open PR N`, `Idle N`, `Events`, `Answer`, `Open session`, `Acknowledged`, `Check coverage`, `Go to next waiting (N)`, `No project`, `opened`, `forked from`, `waits for`.
- Drawing reads no files and no database. Nothing is redrawn while nothing moves, the map is not visible, or it is paused. At most 30 frames a second.
- State is never shown by colour alone. Every card and button has an accessible name.
- 100 sessions with 100 requests: under 8 ms in 95 of 100 frames for layout and drawing, release build.
- `cargo fmt` after every `.rs` edit; clippy without warnings; `///` docs; ASCII only; no new `unsafe`; no production `.unwrap()`/`.expect()`; no new crate.
- Tests go in `tests/test_*.rs` with a `mod` line in `tests/all.rs`; they write only under `target/temp/` or a temporary directory. Every new test is seen to fail without its change. No existing assertion is weakened; a test that lists every pane gains the new one.
- Material components (`codemason_gui::material`) before plain egui widgets.

## Review Focus

1. **A pull request from a fork whose branch is called `main`**: requests into `main` must not appear to wait for it. Tested in Task 2.
2. **Two requests that target each other's branch, or a session forked from a deleted one**: no endless loop, no line to nothing. Tested in Tasks 2 and 4.
3. **A forge or storage read that fails**: the card says `state unavailable`, not `ready to merge`. Tested in Task 2.
4. **A teammate that waits below a leader collapsed in the sidebar, or under an active sidebar filter**: it is on the map and counted. Tested in Task 2.
5. **An update while a person is panning, zoomed in or has a menu open**: the view stays where it is. Tested in Task 5.

---

## Pull request A

### Task 1: Store target branches, fork sources and ends of runs

**Files:** Modify `crates/codemason-storage/src/storage.rs`, `crates/codemason-agent/src/project/requests.rs`; test `crates/codemason-storage/tests/test_session_request_history.rs`, `tests/test_session_delete_fork.rs`, `tests/test_schema_version_fast_path.rs`, `crates/codemason-agent/tests/test_request_problems.rs`.

**Interfaces - Produces:**

```rust
impl Storage {
    /// Rows changed. An empty `base` changes nothing.
    pub fn set_request_base(&self, host: &str, repo: &str, number: u64, base: &str) -> Result<usize>;
    /// The target branch of each request whose branch is known.
    pub fn request_bases(&self) -> Result<HashMap<RequestKey, String>>;
    /// Fork id to the id of the session it was copied from, for sessions not archived.
    pub fn session_forks(&self) -> Result<HashMap<String, String>>;
    /// Keeps how the last run of `kind` in a session ended, in place of an earlier one.
    pub fn set_run_end(&self, end: &RunEnd) -> Result<()>;
    /// Every kept end, oldest first, for sessions not archived.
    pub fn run_ends(&self) -> Result<Vec<RunEnd>>;
    /// Rows removed.
    pub fn delete_run_end(&self, session_id: &str, kind: RunKind) -> Result<usize>;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunKind { Loop, Spec }
/// `data` is JSON that only app-core reads. `ended_at` is Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd { pub session_id: String, pub kind: RunKind, pub data: String, pub ended_at: i64 }
// RequestInfo
/// Target branch; empty when the forge did not say.
pub target_branch: String,
```

Decisions:
- Columns `session_request_history.base_branch TEXT` and `sessions.forked_from TEXT`, added by the column probe of `migrate`. `SCHEMA_VERSION` takes the next free number at the time of merging (32: main took 31 for the scheduled jobs), with the usual paragraph.
- Table `session_run_ends(session_id, kind, data, ended_at)`, primary key `(session_id, kind)`, `kind` as `loop` or `spec`. Deleting a session deletes its rows, in the way the other tables of a session do it. A row with an unknown `kind` is skipped.
- `SessionRequest` does not change: about 30 places build it, and `request_diff_stats` sets the precedent for a map beside it.
- `RequestInfo` reads `base.ref` (GitHub) and `target_branch` (GitLab). `refresh_request_history_with` stores it for every request it reads, so a retargeted request is corrected.
- `fork_session` writes the source. `parent_id` stays `NULL`: it means "sub-agent of", and deleting a parent deletes its children.

- [ ] **Step 1:** Tests, expected to FAIL: `a_request_keeps_its_target_branch` (set, read, retarget, empty changes nothing), `a_fork_knows_its_source`, `deleting_the_source_keeps_the_fork`, `a_version_30_database_gains_the_map_columns` and the same for version 31 (built as `test_version_21_database_gains_the_autofix_columns_it_lacks` does), `the_target_branch_is_read_from_both_forges`, `a_history_refresh_stores_the_target_branch`, `a_run_end_is_kept_until_deleted` (after reopening the file; one per kind; a second replaces the first), `deleting_a_session_deletes_its_run_ends`.
- [ ] **Step 2:** Implement. **Step 3:** Run `timeout 1500 cargo nextest run -p codemason-storage -p codemason-agent -E 'test(request) + test(fork) + test(schema) + test(run_end)'`. Expected: PASS. Commit `feat: store target branches, fork sources and ends of runs`.

### Task 2: The snapshot

**Files:** Create `crates/codemason-app-core/src/session_map.rs`, `tests/test_session_map.rs`; modify `src/lib.rs`, `src/sessions_sidebar_state.rs`, `src/app/state.rs`, `src/app/init.rs`, `src/app/sessions.rs`, `tests/all.rs`.

**Interfaces - Consumes:** Task 1. **Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work { Working, NeedsPermission, NeedsAnswer, NeedsPlan, SpecEnded, LoopEnded, WaitsForAutofix, Unread, Failed, Idle, Paused, Blocked, Done }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus { AutofixPaused, Conflict, ChecksFailed, ChecksRunning, Ready, Open, Unavailable }

pub struct Snapshot { pub projects: Vec<MapProject>, pub counts: Counts, pub waiting: Vec<Waiting> }
pub struct MapProject { pub id: String, pub name: String, pub remote: Option<String>,
    pub sessions: Vec<MapSession>, pub requests: Vec<MapRequest> }
pub struct MapSession { pub id: String, pub title: String, pub branch: Option<String>, pub work: Work,
    pub since: Option<Instant>, pub forked_from: Option<String>, pub loop_run: Option<MapLoop>,
    pub spec_run: Option<MapSpec>, pub agents: Vec<MapAgent>,
    pub requests: Vec<RequestKey> }
/// The running `/loop` of a session: its `LoopSpec` with the budgets that apply, and its progress.
pub struct MapLoop { pub spec: Arc<LoopSpec>, pub steps: u32, pub tokens: u64, pub end: Option<LoopEnd> }
/// `status` as in `Event::LoopTerminated`.
pub struct LoopEnd { pub status: String, pub verification: Option<String>, pub reason: Option<String> }
impl MapLoop {
    /// Used share, 0 to 1, of the budget nearest to its limit; `None` without a limit.
    pub fn progress(&self) -> Option<f32>;
}
/// A `/spec impl` run: `tasks` as `SpecImplState::task_rows` gives them.
pub struct MapSpec { pub spec_id: String, pub specs_root: PathBuf, pub tasks: Vec<SpecTaskRow>, pub state: SpecRunState }
pub enum SpecRunState { Running, Paused, Stopped(String), Finished(SpecOutcome) }
pub struct MapAgent { pub key: String, pub session_id: Option<String>, pub name: String,
    pub work: Work, pub waits_for: Vec<String>, pub depth: usize }
pub struct MapRequest { pub key: RequestKey, pub title: String, pub url: String, pub status: RequestStatus,
    pub detail: String, pub owner: String, pub waits_for: Vec<RequestKey> }
pub struct Counts { pub working: usize, pub needs_you: usize, pub waits_for_autofix: usize,
    pub open_requests: usize, pub idle: usize }
pub enum Waiting { Session { id: String }, SpecRun { session_id: String }, LoopEnd { session_id: String }, Request { key: RequestKey, session_id: String } }
pub struct Filters { pub working: bool, pub needs_you: bool, pub waits_for_autofix: bool,
    pub open_requests: bool, pub idle: bool }

pub fn snapshot(app: &mut App, filters: Filters) -> Snapshot;

// sessions_sidebar_state.rs
/// Agent rows below session `id`, whatever is collapsed or filtered in the sidebar.
pub fn session_agents(app: &App, id: &str) -> Vec<SidebarRow>;
// App: when each session entered its present `Work`; updated in `housekeeping`
pub fn work_since(&self, id: &str) -> Option<Instant>;
```

Decisions:
- `snapshot` calls `refresh_if_dirty` first. `SidebarState` caches three more reads there: `request_bases`, `session_forks`, and the parsed forge status by `RequestKey`, taken from the `autofix_bindings` read that is made already. If an Auto-fix poll does not mark the sidebar dirty, make it do so.
- `session_agents` shares the code of `push_team_rows` and `push_subagents`, with a flag that ignores `collapsed_leaders`; shell tasks are left out; at most the 3 newest finished sub-agents.
- Waiting follows `agent_rows::awaits_user`. Order of `waiting`: `since`, then display order. The clock runs whether or not the map is open; it only compares the pending queues, so it costs no read.
- `WaitsForAutofix`: the session is `Idle` or `Unread` and one of its requests is in `watched_requests`. Work and questions win over it, a paused Auto-fix is not it.
- `needs_you` equals `waiting.len()`. `idle` counts sessions in none of the other groups, `failed` left out.
- `loop_run` comes from `SessionProcessor::active_loops` and `active_loop_specs`. Both are tokio locks and `snapshot` is not async: use `try_read`, and when a lock is taken keep the value of the last snapshot, so that the card does not flicker.
- `spec_run` comes from the view's `spec_impl_state`, which is in memory: no file of the spec is read. `Paused` when `agent_halted` or the session is `Failed`. `Stopped` and `Finished` come from Task 3, because the live state is gone by then.
- `App::session_map: SessionMapState` starts here with what the snapshot has to remember: the `work_since` clock and the last loops. Tasks 3 and 5 add their own fields to it.
- A session is in the group `Needs you` when it, one of its agents, its spec run or one of its requests waits. `counts` are of all sessions, whatever the filters.
- `SpecEnded` is the state of a session that does nothing and whose spec run has stopped or finished; work and questions win over it.
- `LoopEnded` likewise for a loop whose `end` is set; when both apply, `SpecEnded` wins and the session waits for each.
- A session with a spec run and a question of its own waits once, as `Waiting::Session`.
- `MapRequest::detail`: `into <branch>` for a non-default target without a known request, else the open review threads (`no threads open`, `1 thread open`, `N threads open`) when known, else `Auto-fix on`, else empty.
- `Ready` uses the same rule as the Auto-fix card in `autofix_panel.rs`: share its function, do not write a second one.

- [ ] **Step 1:** Tests, expected to FAIL:
  - `each_state_of_a_session` (one session per `Work`, except `SpecEnded` and `LoopEnded`), `each_state_of_a_request` in the order of the spec.
  - `a_request_waits_for_the_one_it_targets`; `a_target_that_is_the_default_branch_never_waits` (another request comes from a branch `main`); `other_repositories_do_not_count`; `requests_that_target_each_other_end` (both lines, no loop).
  - `a_shared_request_is_there_once` (two sessions list its key).
  - `a_collapsed_or_filtered_teammate_still_waits`; `three_finished_agents_at_most`.
  - `unreadable_requests_are_not_ready` (`requests_unreadable = true` gives `Unavailable`).
  - `filters_choose_sessions`, `failed_is_always_shown`, `archived_sessions_are_left_out`.
  - `a_watched_idle_session_waits_for_autofix`; `a_watched_session_that_works_is_working`; `a_paused_watch_is_not_waiting_for_autofix`.
  - `a_loop_shows_its_goal_and_budgets` (the default step budget included), `a_loop_without_limits_has_no_progress`, `a_taken_lock_keeps_the_last_loop`, `a_loop_that_asks_needs_you`.
  - `a_spec_run_shows_each_task` (also `--parallel`), `a_halted_spec_run_waits`, `a_spec_run_with_a_question_waits_once`.
  - `the_longest_wait_is_first`, `a_fork_of_a_deleted_session_has_no_source`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-app-core -E 'test(test_session_map::) + test(sidebar)'`. Expected: PASS. Commit `feat: a snapshot of all sessions and their requests`.

### Task 3: Events

**Files:** Create `crates/codemason-app-core/src/session_map/events.rs`, `tests/test_session_map_events.rs`; modify `src/app/autofix.rs`, `src/app/event_handler.rs`, `src/app/state.rs`, `src/app/init.rs`, `tests/all.rs`.

**Interfaces - Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome { Woken, Queued, NotDelivered, Notice }
pub struct MapEvent { pub nr: u64, pub at: Instant, pub session_id: String,
    /// `None` for loops and spec runs.
    pub request: Option<RequestKey>, pub kind: String, pub text: String, pub outcome: Outcome }
/// Newest first, at most 50.
pub struct MapEvents { /* .. */ }
impl MapEvents { pub fn push(&mut self, event: MapEvent); pub fn iter(&self) -> impl Iterator<Item = &MapEvent>; }
```

Decisions: recorded in `handle_autofix_trigger`, after its two checks for stale triggers and with what it then did, so that the map never shows a wake-up that was not delivered as one that was. `text` comes from `kind_reason` for `ci`, `conflict` and `review`; the others get `ready to merge`, `Auto-fix paused`, `merged` or `closed` (from the summary's state), `Auto-merge failed`; an unknown kind shows the summary. `LoopTerminated` becomes an event of kind `loop` in `handle_event`, for background sessions too, with the texts of the spec chosen by its `status`. No event is stored in the database.

Ends of runs, both kinds: written with `Storage::set_run_end` when they happen, read back with the sidebar's other storage reads (`refresh_storage_if_dirty`) into `SessionMapState::run_ends`, which the snapshot uses. `data` is a serde form of `MapLoop` or `MapSpec`. If the write fails, the card is shown from memory and a warning is logged; if the delete of an acknowledgement fails, the card stays and the status line says so. A row that cannot be parsed gives no card and a warning, and stops nothing else. After a restart `since` is worked out from `ended_at`.

Ended loops: the processor drops spec and tracker before it publishes `LoopTerminated`, so the completion card is made from the last loop that `SessionMapState` remembers for the session, with the steps of the event. The clock in `housekeeping` must therefore remember a running loop whether or not the map is open; a loop that ended before it was seen still gets a card, with an empty goal left out. Kept by session id until `App::acknowledge_loop(&mut self, session_id: &str)` or a new loop in that session; not by opening the session, nor by a turn.

Spec runs: `advance_spec_impl` clears the run in six places, and four of them (invalid id, unreadable spec, no task at the rank, failed write) leave no `SettledSpec`. All six go through one new `App::end_spec_impl(&SpecImplState, SpecOutcome)`, which clears the live state and pushes the event; the messages in the transcript and the settled cards stay as they are. It also keeps the `MapSpec`, stopped or finished, by session id, until `App::acknowledge_spec(&mut self, session_id: &str)` or a new run in that session; not by opening the session, nor by a turn. `App::spec_coverage_report(&self, session_id: &str) -> Result<String, String>` reads the spec of the ended run below its `specs_root` and gives `Spec::coverage_report`, as `/spec coverage` does; share the reading with that command.

Each advance pushes `T-006 done (6 of 14)`, one event for a parallel group.

- [ ] **Step 1:** Tests, expected to FAIL: `each_kind_becomes_an_event`, `a_busy_session_is_queued`, `a_full_queue_is_not_delivered`, `a_stale_trigger_is_no_event` (Auto-fix off; another request bound), `each_end_of_a_loop_is_an_event` (focused and background session), `an_ended_loop_waits_until_acknowledged` (each status; opening the session and a turn keep it), `a_new_loop_replaces_the_ended_one`, `a_loop_never_seen_still_gets_a_card`, `ended_runs_survive_a_restart` (a second `App` on the same database shows both cards; acknowledged there, a third shows none), `a_broken_stored_end_is_skipped`, `coverage_of_an_ended_spec_is_the_commands_report` (also after a restart, and with the app in another directory), `coverage_of_a_deleted_spec_is_an_error`, `a_failed_acknowledgement_keeps_the_card`, `each_advance_of_a_spec_is_an_event`, `every_way_a_spec_run_ends_is_an_event` (all six), `an_ended_spec_run_waits` (`SpecEnded` in the snapshot, one `Waiting::SpecRun`), `an_ended_spec_run_stays_until_acknowledged` (stopped and finished; opening the session and a turn keep it), `a_new_spec_run_replaces_the_ended_one`, `the_newest_is_first_and_fifty_are_kept`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-app-core -E 'test(session_map) + test(autofix) + test(spec)'`. Expected: PASS. Commit `feat: record Auto-fix events for the session map`.

### Task 4: The layout

**Files:** Create `crates/codemason-gui/src/panels/session_map.rs` (module root, empty pane), `src/panels/session_map/layout.rs`, `tests/test_session_map_layout.rs`; modify `src/panels.rs`, `tests/all.rs`.

**Interfaces - Consumes:** `Snapshot`. **Produces:**

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CardId { Session(String), Loop(String), Spec(String), Agent(String), Request(RequestKey) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind { Opened, Agent, ForkedFrom, WaitsFor }
pub struct Line { pub from: CardId, pub to: CardId, pub kind: LineKind, pub points: Vec<Pos2>, pub is_live: bool }
pub struct Lane { pub project: String, pub rect: Rect }
pub struct MapLayout { pub lanes: Vec<Lane>, pub cards: Vec<(CardId, Rect)>, pub lines: Vec<Line>, pub size: Vec2 }
/// Pure. `columns` boxes side by side.
pub fn lay_out(snapshot: &Snapshot, columns: usize) -> MapLayout;
/// The number of columns with which the map is largest when fitted into `view`.
pub fn best_columns(snapshot: &Snapshot, view: Vec2) -> usize;
```

Decisions: session card 250 x 74, loop and spec cards 400 x 74 directly below their session, indented by 28, the loop first, agent card 222 x 32 indented by 28 a level, request card 236 x 74. Requests stand in one column beside their owner; no request stands beside a loop or spec card, which reaches below that column, and lines pass at its right. A line between neighbours in a column is straight; any other runs in the gutter at the side of the column (left for forks, right for requests), each on a track of its own. A box goes to the shortest column. `columns` is chosen anew only for `Fit` and when a project appears or goes, so that resizing does not rearrange the map. `Line::is_live` is true for `Opened` and `Agent` lines whose session or agent is `Working`.

- [ ] **Step 1:** Tests, expected to FAIL: `no_two_cards_overlap` and `every_card_is_inside_its_box` (over 40 generated snapshots with a fixed seed), `lines_of_other_cards_cross_no_card`, `a_fork_without_its_source_has_no_line`, `a_working_session_has_live_lines`, `the_same_snapshot_gives_the_same_layout`, `an_empty_snapshot_has_no_size`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-gui -E 'test(test_session_map_layout::)'`. Expected: PASS. Commit `feat(gui): lay out the session map`.

### Task 5: Drawing, motion and controls

**Files:** Create `src/material/map_card.rs`, `src/panels/session_map/draw.rs`, `tests/test_session_map_gui.rs`; modify `src/material/mod.rs`, `src/panels/session_map.rs`, `src/icons.rs` and the bundled icon font (a pause glyph), `docs/NEWUI.md` (component list).

**Interfaces - Produces:**

```rust
// material/map_card.rs
pub enum MapTone { Working, Waiting, Good, Bad, Resting, Done }
pub struct MapCard<'a> { pub title: &'a str, pub detail: &'a str, pub state: &'a str, pub icon: Icon,
    pub tone: MapTone, pub is_small: bool, pub is_round: bool, pub action: Option<&'a str> }
pub struct MapCardResponse { pub card: Response, pub action: Option<Response> }
pub fn map_card(ui: &mut egui::Ui, palette: &Palette, rect: Rect, card: &MapCard<'_>, pulse: f32) -> MapCardResponse;
// panels/session_map.rs
pub fn session_map_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette);
```

Decisions:
- What the pane keeps lives on `App` as `session_map: SessionMapState { snapshot, read_at, update_secs, is_paused, filters }`, so that the tab and the window show one map. View, card positions in motion and `columns` are egui state.
- The rate is read from the settings once, at start, and written when it is chosen. A stored value that is not one of the five becomes 2.
- `map_card` reads `title, state` as its accessible name, and `<action> <title>` for its button. `action` is `None` in this pull request, except `Acknowledged` (tick icon) on an ended loop or spec run: it needs no jump, calls `App::acknowledge_loop` or `App::acknowledge_spec`, and the card goes at once, not with the next update. An ended spec run has a second, outlined button `Check coverage`, left of it: it reads the report once, when pressed, and shows it in a Material dialog of the window that has the map, scrollable, with `Close`.
- Motion uses `motion_time` (0 turns all of it off) and `request_repaint_after(33 ms)` for the viewport that draws, only while something moves. Otherwise the next wake is the next update.
- Pressing a request opens its `url` with `App::open_url`. Session cards take no press yet.
- Events: the pane keeps the highest `nr` it has seen. A new one is drawn at once for 5 s (pulse from request to session, outlines, label), without waiting for the update; its arrival already wakes the window that receives the event, and the pane asks the viewport of its own window for a frame. The strip is three lines high and scrolls. Lines take no press yet (Task 9).
- Loops and spec runs share `material::run_card(ui, palette, rect, &RunCard { title, detail, progress, facts, tone, actions })` in `src/material/run_card.rs`, on the existing `paint_linear_progress`. Token counts are shortened by the app's own formatter. Its accessible name reads all its lines.
- When no project is shown: `panels::empty_state` with `No active sessions` and, when there are idle ones, `Show idle sessions`.

- [ ] **Step 1:** Tests with egui_kittest, expected to FAIL: `cards_say_their_state_in_words`, `chips_filter_the_map`, `the_rate_is_remembered`, `a_wrong_stored_rate_is_two_seconds`, `the_map_reads_at_the_chosen_rate` (count of updates over 10 simulated seconds at 1, 2 and 5), `paused_reads_nothing_and_does_not_move`, `an_idle_map_asks_for_no_frames` (repaint delay of at least the rate), `without_animations_nothing_moves`, `an_update_keeps_the_view` (pan and zoom, then an update with a new session), `fit_shows_every_card`, `a_spec_card_follows_the_run` (advance one task, then the next update), `the_tooltip_of_a_spec_lists_every_task`, `a_stopped_spec_says_why`, `a_loop_card_says_its_criteria`, `the_tooltip_of_a_loop_has_what_does_not_fit`, `a_loop_that_ends_gets_a_completion_card_and_is_an_event`, `acknowledged_removes_the_card_at_once` (loop and spec run; also with a 30 s rate, and while paused), `check_coverage_shows_the_report_and_keeps_the_card`, `check_coverage_says_why_it_failed`, `an_event_is_drawn_before_the_next_update` (rate 30 s), `an_event_ends_after_five_seconds`, `an_event_of_a_hidden_session_is_in_the_strip`, `a_paused_map_lists_events_without_motion`, `every_control_is_reached_with_tab`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-gui -E 'test(session_map) + test(material)'`. Expected: PASS.
- [ ] **Step 4:** Draw 100 sessions with 100 requests in a release test marked `#[ignore]`, and write the time below. **Over 8 ms in more than 5 of 100 frames: stop and show the user.** Commit `feat(gui): draw the session map`.

### Task 6: The tab and its window

**Files:** Modify `src/dock.rs`, `src/panel_windows.rs`, `src/shell/panel_windows.rs`, `src/shell/dock_view.rs`, `src/shell/actions.rs`, `src/shell/input.rs`, `crates/codemason-app-core/src/shortcuts.rs`; tests `tests/test_dock.rs`, `tests/support/panel_windows.rs`, `tests/test_panel_windows_gui.rs`, `tests/test_tab_tear_off.rs`.

- [ ] **Step 1:** Merge `origin/main`. If session windows changed `PanelWindows` to `WindowKey`, follow that.
- [ ] **Step 2:** Tests, expected to FAIL: `the_session_map_is_a_tab_beside_the_workflow`; `an_older_layout_gets_the_map_tab_once` (a file saved with `workflow_tab: true` and no map; the transcript stays in front); `the_place_that_a_person_gave_the_map_is_kept`; `(PaneId::SessionMap, "window.session_map")` in `PANES`, which runs the existing window tests over it; `the_map_goes_on_while_the_main_window_is_minimized`.
- [ ] **Step 3:** Implement `PaneId::SessionMap`: label `Session map`, permissions and `can_tear_off` as `Workflow`, `pane_wanted` always true, first window size `LARGE`. `place_workflow_tab` becomes `place_chat_tab(pane, after)`, used for both; the layout file gets `session_map_tab`. Actions without a default key: `view.session_map` (`Show Session Map`) and `window.session_map` (`Move Session Map to Own Window`). The tab title gets `(N waiting)` from `Counts::needs_you`.
- [ ] **Step 4:** Run `timeout 1500 cargo nextest run -p codemason-gui --no-fail-fast`. Expected: PASS. Commit `feat(gui): the session map is a tab with a window of its own`.

### Task 7: Documents and the whole check

- [ ] **Step 1:** Update `SPEC.md`, `QUICKSTART.md`, `GUI-QUICKSTART.md` and `CHANGELOG.md`.
- [ ] **Step 2:** Run the app (skill `run`) with several sessions, take a screenshot of the torn-off window and show it to the user beside the mockup.
- [ ] **Step 3:** Run `cargo fmt --check`, `cargo clippy --workspace --all-targets`, every `scripts/check-*`, `cargo test --doc -p codemason-storage`, and once `timeout 1500 cargo nextest run --workspace --no-fail-fast`, output to `target/temp/`. Expected: all pass. Push the branch; ask the user before opening a pull request.

---

## Pull request B

### Task 8: Go to a session, wherever it is shown

**Files:** Create `crates/codemason-gui/src/shell/reveal.rs`, `tests/test_session_map_jump.rs`; modify `src/shell.rs`, `src/shell/dock_sync.rs`, `crates/codemason-app-core/src/session_map.rs`.

**Interfaces - Consumes** (session windows): `App::has_session_window(&str) -> bool`, `PanelWindows::raise(&egui::Context, &WindowKey)`. **Produces:**

```rust
// app-core: asked by the map, taken by the shell after the pane is drawn
pub fn request_reveal(&mut self, session_id: &str);
pub fn take_reveal_request(&mut self) -> Option<String>;
/// The open session in whose view the question of `id` can be answered; `id` itself when it has a view.
pub fn answering_session(&self, id: &str) -> String;
// shell/reveal.rs
impl Shell { pub(super) fn reveal_session(&mut self, ctx: &egui::Context, id: &str); }
```

Decisions: with a window, `reveal_session` only raises it and does not call `switch_to_session`. Without one: `switch_to_session`, then `raise_main`. A refused focus is handled by `raise` as for every window. An error of `switch_to_session` (the session was deleted meanwhile) goes to the status line of the main window, and the map reads again at once. The request is followed also while the main window is not drawn (`go_on_without_main`).

- [ ] **Step 1:** Tests over the whole `Shell` with `FakeWindows`, expected to FAIL: `a_session_with_a_window_is_raised_there` (the main window is not raised, and its selected session is the same), `a_session_without_a_window_opens_in_the_main_one`, `an_agents_question_opens_where_it_is_answered` (once in a window, once in the main one), `a_window_that_gets_no_focus_asks_for_attention` (that one, not the main one), `a_deleted_session_is_reported`, `it_works_from_a_torn_off_map_with_the_main_window_minimized`, `the_map_stays_open`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-gui -E 'test(session_map) + test(session_windows) + test(panel_windows)'`. Expected: PASS. Commit `feat(gui): go to a session in the window that shows it`.

### Task 9: The buttons

**Files:** Modify `src/panels/session_map.rs`, `src/panels/session_map/draw.rs`; test `tests/test_session_map_jump.rs`; documents as in Task 7.

- `Answer` on what waits, `Open session` on a request with Auto-fix paused and on a paused spec run, `Go to next waiting (N)` in the toolbar, and the press on session cards, agent cards and event lines, all through `request_reveal(answering_session(id))`.
- `Go to next waiting` remembers the last one it went to and goes on after it, back to the first at the end. An agent that has no session yet takes no press.

- [ ] **Step 1:** Tests, expected to FAIL: `answer_goes_to_the_session` (permission, question, plan, teammate), `open_session_does_not_resume_autofix`, `open_session_does_not_resume_a_spec_run`, `going_to_an_ended_run_keeps_its_card`, `next_goes_through_all_and_starts_again`, `next_is_gone_when_nothing_waits`, `an_answered_question_loses_its_button_with_the_next_update`, `a_card_is_pressed_with_enter`, `an_event_line_goes_to_its_session`.
- [ ] **Step 2:** Implement. **Step 3:** Repeat Task 7, Steps 1 to 3. Commit `feat(gui): jump from the session map to what waits`.

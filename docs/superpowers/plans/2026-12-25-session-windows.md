# Session Windows Implementation Plan (tear-off tabs, part 2)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person tears the transcript of a session off into a window with a full prompt, for as many sessions as they like, and works in each as in the main window.

**Architecture:** The `App` keeps one current session. A window makes its session the current one while it draws or takes input, with the swap that background sessions already use, extended by the state that each window has for itself. A command that selects a session or opens a panel runs in the main window instead. The windows are egui deferred viewports that borrow the one `Shell`, as the panel windows do.

**Tech Stack:** Rust 2024, the egui/eframe 0.37 fork, craft-ui docking, tokio, egui_kittest, criterion, cargo nextest.

**Spec:** [`docs/superpowers/specs/2026-12-24-tear-off-tabs-design.md`](../specs/2026-12-24-tear-off-tabs-design.md), "Part 2: session windows", "Which session a command works on", "How it is built", "Speed".

## Three pull requests

| Pull request | Tasks | Useful by itself because |
| --- | --- | --- |
| A: results go to their own session | 1 to 4 | Today a late result can land in the wrong session, or be lost, when the person selects another one meanwhile |
| B: the inner part of session windows | 5 to 8 | Other work builds on it: the app can act for the session of a window |
| C: session windows | 9 to 13 | The windows, which a person can open |

B starts when A is merged, and C when B is. Task 2 can stop the work: see its last step.

## Global Constraints

- One window per session. The main window always keeps a `Transcript` tab.
- Never lose a draft, an attachment or a queued prompt because a window was closed. Never send a prompt or an answer to another session than the one its window shows.
- Texts, exactly: the note `This session is open in its own window` with `Show window` and `Bring it back`; the titles `codemason - <session name>` and `codemason - <session name> (answer needed)`.
- Windows in which nothing changes cost no redraw while the app is idle. One streaming session must not lay the transcripts of the other windows out again. Four windows of 1,000 messages, one streaming, stay under 16 ms of app-core and layout time per frame in a release build.
- Drawing and typing read no files. Only a command that runs switches the project's services.
- Not included: reopening windows after a restart, dragging a window back, the terminal frontend, several workflow windows (part 3).
- `cargo fmt` after every `.rs` edit; clippy without warnings; `///` docs; ASCII only; no new `unsafe`; no production `.unwrap()` or `.expect()`; no new crate in the lockfile.
- Tests go in `tests/test_*.rs`, with a `mod` line in `tests/all.rs`. They write only under `target/temp/` or a temporary directory. No existing assertion is weakened. Every new test is seen to fail without its change.
- Material components (`codemason_gui::material`) before plain egui widgets.

## Facts the tasks rely on

Read in the code at `ac1620d9`. Paths without a crate are in `crates/codemason-app-core/src/app/`.

- `enter_background`/`leave_background` (`sessions.rs`) swap a parked session in by its **index**, and save the status line, the `/` and `@` menus and `cwd_path`. `with_origin_session` swaps only the view, and runs on the **selected** session when the origin is closed.
- Slash commands take no session: they act on `self.session` and `self.cwd_path`. `switch_project_services` runs only when the selected session changes.
- A parked session's queued `/` command waits until the session is selected (`advance_input_queue`, `queue_awaits_focus`). After a compaction a parked session's whole queue waits (`resume_queue_after_compaction` runs for the selected session only).
- `SLASH_COMMANDS` (`state.rs`) lists the commands, without `compress` and `security-analyzer`. Subcommands are only `match` arms.
- egui's temporary memory and text-field states are shared by all windows; the keyboard focus, areas and the cache of laid-out text are kept per window.
- The GUI handles no file that is dropped on the window. The spec lists dropping for the prompt, so Task 11 adds it, for the main window too.

## Review Focus

1. **The selected session changes while a window's session is current** (a command, an event, a deletion): each session is back in its place afterwards. Tested in Task 5.
2. **`y` or Enter typed in one window while another session asks for a permission**: nothing is answered there. Tested in Task 10.
3. **A window is closed with a draft, an attachment, a queue or an open file dialog**: all of it is there when the session is selected. Tested in Tasks 8 and 11.
4. **Two sessions of different projects**: `/` and `@` offer, and commands use, what the window's project has. Tested in Tasks 5 and 6.
5. **The main window is minimized** while a command in a session window needs it: the command runs, and the main window asks for attention once. Tested in Task 9.

---

## Pull request A

### Task 1: Split `shell.rs`

**Files:** Modify `crates/codemason-gui/src/shell.rs` (2,382 lines); create in `src/shell/`: `dock_view.rs`, `dock_sync.rs`, `overlays.rs`, `input.rs`, `actions.rs`, `background.rs`.

Only moves; visibility becomes `pub(super)` where needed.

| File | Gets |
| --- | --- |
| `dock_view.rs` | `show_dock`, `messages_body`, `placeholder`, `m3_dock_style`, `tab_click_keys` |
| `dock_sync.rs` | `sync_panes`, `sync_dock`, `follow_workflow_request`, `bring_to_front`, `go_to_tab`, `sync_pinned_tabs`, `front_key_panes`, saving the layout |
| `overlays.rs` | The dialogs block of `show`, from `is_asking` to `image_view::show`, as `show_overlays(&mut self, ctx, palette)` |
| `input.rs` | `split_at_tab_key`, `route_keys`, `send_keys`, `run_dialog_keys`, `drop_waiting_input` |
| `actions.rs` | `run_action`, `run_ribbon_action`, `run_service_command`, `run_cron_request`, `run_review_it`, `run_wrap_it`, `run_cleanup`, `pump_cleanup` |
| `background.rs` | `logic`, `housekeeping`, `poll_timers`, `drain_sources`, `apply_file_answers`, `finish_quit` |

- [ ] **Step 1:** Move the functions. No body changes.
- [ ] **Step 2:** Run `timeout 1500 cargo nextest run -p codemason-gui --no-fail-fast` and clippy. Expected: the same number of tests as before, all PASS. No test file changes.
- [ ] **Step 3:** Commit `refactor(gui): split the shell into files`.

### Task 2: Measure what more windows cost

**Files:** Create `crates/codemason-gui/benches/bench_session_windows.rs`, `crates/codemason-gui/tests/test_messages_windows.rs`; modify `crates/codemason-gui/Cargo.toml` (`criterion` from the workspace, `[[bench]] harness = false`), `tests/all.rs`.

The bench draws four `MessagesView`s, each with a session of 1,000 messages (text, code blocks and tool calls), in four viewports of one `egui::Context`. One iteration appends 40 characters to the last message of the first session, then runs one pass per window, tessellation left out.

- [ ] **Step 1:** Write the test `a_streaming_session_lays_out_only_itself`: after a warm-up frame, a change in one session gives `layout_count() == 0` for the other three views. Break it on purpose once (share one view between two sessions) to see it fail.
- [ ] **Step 2:** Write the bench. Run `cargo bench -p codemason-gui --bench bench_session_windows`, output to `target/temp/`.
- [ ] **Step 3:** Write the figure for one and for four windows into this file, below this step. **Over 16 ms for four: stop, and show the user the figures before Task 3.** Commit `bench: four transcripts at once`.

Measured 2026-12-25, release build, 11th Gen Intel Core i7-1165G7 @ 2.80GHz, median time of one frame:

| Windows of 1,000 messages | Per frame |
| --- | --- |
| 1, streaming | 0.46 ms |
| 4, one streaming | 1.05 ms |
| 4, nothing changing | 0.75 ms |

The figures are for the transcripts only, not for a whole frame of the app. They leave out the session swap (app-core time, which the 16 ms constraint counts), the rest of each window (prompt, ribbon and other chrome), the event handling around the append, and tessellation. Each window also has an `App` of its own, as app-core has no public way to draw a parked session yet.

### Task 3: A late result goes to the session it was started for

**Files:** Create `app/late_results.rs`, `crates/codemason-app-core/tests/test_late_results.rs`; modify the files in the table.

**Interfaces - Produces:**

```rust
impl App {
    /// Run `f` with the open session `id` as the current one. `None` when it is closed.
    pub(crate) fn with_open_session<R>(&mut self, id: &str, f: impl FnOnce(&mut Self) -> R) -> Option<R>;
    /// Put `text` in the transcript of `id`; for a closed session, in the log and in its
    /// stored notices (`Storage::add_session_notice`), which it shows when it is opened.
    pub(crate) fn report_to_session(&mut self, id: &str, text: &str);
}
```

`with_origin_session` is removed, so that nothing falls back to the selected session. A job started while no session has an id keeps `None`, and reports to the log.

| Result | Where | Change |
| --- | --- | --- |
| `/new`, `/spec govcreate`, `/bench run`, `/websearch test` | `newproj.rs`, `slash.rs`, `bench.rs`, `session_ops.rs` | Closed origin: progress is dropped, the outcome goes through `report_to_session` |
| `/codeindex` build and reindex | `session_ops.rs` | Record the origin |
| Detached sub-agent | `launch.rs` | Origin in `SubagentLaunch` |
| Plugin and connector install, `/plugins stores --check` | `session_ops.rs` | Origin with the result; the one-place results become a `Vec` |
| `/github login` | `slash.rs`, `event_handler.rs` | A second login while one runs is refused; the outcome goes to the origin |
| Code index and MCP startup reports | `startup.rs`, `state.rs` | Into the session that was selected when the services started |
| External editor, session closed meanwhile | `../external_editor.rs` | No draft is replaced; the text goes through `report_to_session` |
| `ReportBlock` and `AgentError` for a closed session | `event_handler.rs` | `report_to_session`, once per event |
| `AgentNotice` for a closed session | `event_handler.rs` | To the log: most are progress, which is old when the session is opened. Trigger and review notices are stored, as today |

A question of a sub-agent without an open parent stays in the selected session: someone has to answer it. MCP notifications stay there too, by design.

- [ ] **Step 1:** Tests, expected to FAIL. For each row: start in session A, select B, deliver: the text is in A and not in B. The same with A closed: B is unchanged, and A shows it when opened again. Also `a_closed_sessions_editor_text_replaces_no_draft`.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-app-core`. Expected: PASS. Commit `fix: a late result goes to the session that asked for it`.

### Task 4: Checks and queues of a session that is not selected

**Files:** Modify `wrap_it.rs`, `merge_it.rs`, `check_it.rs`, `newproj.rs`, `slash.rs`, `sessions.rs`, `research_plan.rs`; test `tests/test_late_results.rs`.

- `Wrap it`, `Merge it` and `Check it` are applied to their session with `with_open_session` instead of being dropped. When it is closed: nothing is started, and a merge that was done is reported with `report_to_session`.
- A second `/new` or `/spec govcreate` while one runs is refused with `[warn] /new is already running` or `[warn] /spec govcreate is already running`. Today it takes over the output of the first.
- `poll_background_sessions` also runs `resume_queue_after_compaction` and `poll_context_snapshot_refresh`, and ends the run-cost banner.
- `research_plan` becomes a queue; its gates are keyed by project folder and item name.

- [ ] **Step 1:** Tests, expected to FAIL: `a_branch_check_lands_in_its_session` (for all three), `a_done_merge_is_reported_for_a_closed_session`, `a_second_new_is_refused` (the first one's output stays in its session), the same for govcreate, `a_parked_queue_goes_on_after_compaction` (plain message), `two_research_plans_wait_in_turn`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `fix: checks and queues go on in a session that is not selected`.
- [ ] **Step 4:** Update `CHANGELOG.md` and `SPEC.md`, run the whole check of Task 13 Step 3, and ask the user before pushing pull request A.

---

## Pull request B

### Task 5: app-core works on the session of a window

**Files:** Create `app/session_windows.rs`, `tests/test_session_windows.rs`; modify `sessions.rs`, `state.rs`, `init.rs`, `session_ops.rs`, `slash.rs`, `project_services.rs`, `plugin.rs`.

**Interfaces - Produces:**

```rust
/// Proof that a window's session is current. Give it back to `leave_session`.
#[must_use]
#[derive(Debug)]
pub struct EnteredSession { /* id of the selected session, the main window's own state */ }

impl App {
    pub fn open_session_window(&mut self, id: &str) -> Result<(), String>;
    pub fn close_session_window(&mut self, id: &str);
    pub fn has_session_window(&self, id: &str) -> bool;
    /// In the order in which they were opened; closed and deleted sessions are left out.
    pub fn session_windows(&self) -> Vec<String>;
    /// `None` when the session has no window, or another one is entered already.
    pub fn enter_session(&mut self, id: &str) -> Option<EnteredSession>;
    pub fn leave_session(&mut self, entered: EnteredSession);
    /// The session whose window has the keyboard; `None` for the main window.
    pub fn note_focused_window(&mut self, id: Option<&str>);
    /// `codemason - <name>`, with `(answer needed)` while the session waits for a person.
    pub fn session_window_title(&self, id: &str) -> String;
}
```

Decisions:
- `leave_session` finds the selected session by its id, never by the index at entry.
- When the window's session is also the selected one, there is no swap of the session, but the window state is swapped all the same.
- **State per window** (`WindowState`, exchanged with the `App` fields on entry): the status line with its timer and snapshot, `slash_menu`, `file_menu`, `context_menu`, `context_menu_message`, `text_selection`, the queue menu, list and clear question, `esc_stops_turn`. `show_memory` is `false` in a window, because the prompt gives Up, Down, Enter and Delete to the memory panel while it is set.
- **Menus per project** (`ProjectMenus`, by project root): the skill registry, user commands, plugin commands, agents and the file list. They are filled when the window opens, exchanged on entry, and filled again after `/reload`, a plugin change or `/browse_refresh`.
- **Services:** `execute_slash_command` and `!` commands switch the project's services when the entered session has another project, and switch back at their end, also after an early return.
- When the selection changes while a session is entered, the project services end up as those of the session that is selected afterwards, and no index is parked under another project's folder (`switch_project_services` parks what is loaded under `cwd_path`, which an entered session has replaced). The same for `with_open_session`, whose closure must not change the selection until then.
- Entering a session inside another one becomes normal: `mark_parked_unread` and `refuse_in_session` (`late_results.rs`) must ask whether the session is on screen (selected, or with a window), not `in_background_swap`, which is also set when the selected session is entered from a parked one.
- Events and polls of a session with a window go through `enter_session`, so that their status is shown in its window. Others go on with `enter_background`.
- An open window counts as selected for the queue: `in_background_swap` stays `false`, and `resume_queue_after_focus` runs for each window.
- `poll_timers` and `next_timer_due` cover the status line, the banner and the question countdown of every window.
- A session with a window is not marked unread, and sends no "waiting" or "finished" notification, while `note_focused_window` names it. The view of a finished sub-agent stays while it has a window.

- [ ] **Step 1:** Tests, expected to FAIL:
  - `typing_sending_and_queueing_touch_one_session`; the same for attaching, stopping a turn and answering a permission.
  - `the_selection_may_change_while_entered`: enter A, `switch_to_session(C)` runs inside, leave: A, B and C each have their own messages and draft, and none is there twice.
  - `a_selection_change_while_entered_keeps_the_projects_apart`: the same with three projects; afterwards the code index, spec manager, commands, `cwd` and branch are those of the selected session's project.
  - `each_window_has_its_status_and_menu`.
  - `the_menu_offers_what_the_project_has`: two projects with different `commands/*.md`; after opening, both are deleted from the disk and typing `/` still lists each in its own window.
  - `a_command_uses_the_services_of_its_project`, and the main window's services are the same objects afterwards, also when the command fails.
  - `a_queued_command_runs_in_an_open_window`; without a window it waits, as today.
  - `a_focused_window_is_read`, `a_finished_sub_agent_stays_in_its_window`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: work on a session that is not selected`.

### Task 6: Where a command shows its result

**Files:** Create `app/command_place.rs`, `tests/test_command_place.rs`; modify `input_handler.rs`, `session_ops.rs`, `shortcuts.rs`, `palette.rs`.

**Interfaces - Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPlace { Session, Selects, Panel, App }

impl App {
    /// User and plugin commands go before the built-in ones, and are `Session`.
    pub fn command_place(&self, line: &str) -> CommandPlace;
    /// What a window has asked the main one to do, taken once.
    pub fn take_main_requests(&mut self) -> Vec<MainRequest>;
    /// Do it. Call it when no session is entered.
    pub async fn run_main_request(&mut self, request: MainRequest) -> MainOutcome;
}
/// The place of a keyboard or palette action; a test covers every id of `action_catalog`.
pub fn action_place(id: &str) -> CommandPlace;
```

`Session` and `App` run at once in the window. `Selects` and `Panel` become a `MainRequest` with the session's id: the main window selects this session first, and then runs the command as if it was typed there. So a new session gets the model, agent and folder of the window. If `Selects` leaves the window's session selected (no match, an error), the session that was selected before is selected again, and the message appears in the window.

| Place | Commands |
| --- | --- |
| `Selects` | `/session` with `new`, `switch`, `close`, `fork`, `archive`, `delete` |
| `Panel` | `/log`, `/task`, `/memory` without arguments, `/memory show`, `/workflow` with `view`, `edit`, `new`, `run` |
| `App` | `about` `alog` `automation` `backend` `config` `connectors` `cron` `db` `doctor` `exit` `gcf` `github` `gitlab` `help` `i18n` `mcp` `mouse` `plugins` `provider` `provider_reset` `quit` `reload` `router` `sandboxes` `security` `security-analyzer` `stats` `status` `theme` `thinking-display` `update` `verbosity` `webapi` `websearch` `yolo` `editlog`; `/init config`; `/drift` with `on`, `off`, `export`; `/review` with `on`, `off`, `model`; `/project` with `list`, `add`, `prune`, `remove` |
| `Session` | Everything else in `SLASH_COMMANDS`, `compress`, all other subcommands, skills, user and plugin commands, `!` commands |

This differs from the examples in the spec in two places, because of what the code does: `/triggers` keeps its rules per session, so it is `Session`; `/log clear` clears the log files of the project, so only `/log` alone is `Panel`.

| Place | Actions and keys |
| --- | --- |
| `Selects` | `session.new`, `picker.session`, Ctrl+N, Ctrl+Up, Ctrl+Down, Alt+R, Alt+S. They act on the main window without selecting the window's session first |
| `Panel` | `panel.*`, `workflow.edit`, `workflow.view`, `view.workflow`, `window.*` for a panel. `view.transcript` puts the keyboard in the window's prompt |
| `App` | `mode.yolo`, `mode.edit_log`, `mode.gcf`, `app.quit` |
| `Session` | All others, `palette.show`, `picker.model`, `picker.agent` and `help.shortcuts` included |

- [ ] **Step 1:** Tests, expected to FAIL: `every_command_has_a_place` (the table names each trigger of `SLASH_COMMANDS` and the two aliases, and nothing else), `every_session_and_workflow_subcommand_has_a_place` (compares the table with the arms in `handle_session_command` and `slash/workflow.rs`, read with `include_str!`), `every_action_has_a_place`, `a_user_command_named_session_runs_in_the_window`, `session_new_from_a_window_takes_its_model_and_folder`, `a_switch_without_a_match_changes_no_selection`, `closing_from_a_window_closes_that_session`, `a_queued_switch_runs_in_the_main_window`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: commands know in which window they act`.

### Task 7: The prompt and the transcript can be drawn twice

**Files:** Create `crates/codemason-gui/src/window_slot.rs`; modify `panels/prompt.rs`, `panels/queue.rs`, `panels/messages.rs`, `panels/question_widget.rs`, `panels/plan_widget.rs`, `panels/status_bar.rs`, `page.rs`, `dialogs/context_menu.rs`, `dialogs/mod.rs`, `dialogs/answer_guard.rs`, and the users of `prompt_id`; test `tests/test_window_input.rs`.

**Interfaces - Produces:**

```rust
/// `id` in the main window, and an id of its own in every other one.
pub(crate) fn window_slot(ctx: &egui::Context, id: egui::Id) -> egui::Id;
pub fn prompt_id(ctx: &egui::Context) -> egui::Id;   // was prompt_id()
```

Per window from now on: the prompt's text state, heights and right-press record; the attach menu; the scroll position of the completions; the field height; jump to end; jump to a research card; collapse all; the open rows of the transcript; the focus records of the question and plan widgets; the transcript area and pending clicks of the context menu; the dialog-was-open flag. The answers that a person has begun to write in a question stay keyed by session and request. `question_widget::reconcile` drops only drafts of the session it is given.

- [ ] **Step 1:** Tests, expected to FAIL, each with two prompts and transcripts in two windows: `each_prompt_has_its_cursor_and_height`, `jump_to_end_moves_one_transcript`, `the_attach_menu_opens_in_one_window`, `collapse_all_acts_on_one_window`, `a_half_written_answer_survives_a_frame_of_another_session`.
- [ ] **Step 2:** Implement. Search `src/panels` and `src/dialogs` for `insert_temp` and list in the commit message what stays shared, and why.
- [ ] **Step 3:** Run `cargo nextest run -p codemason-gui`. Expected: PASS. Commit `refactor(gui): prompt and transcript state per window`.

### Task 8: A session in its own window

**Files:** Create `src/shell/session_windows.rs`, `tests/test_session_windows_gui.rs`; modify `src/panel_windows.rs`, `src/shell/shared.rs`, `src/shell/panel_windows.rs`, `src/shell/dock_view.rs`, `src/panels/status_bar.rs`, `tests/support/panel_windows.rs`.

**Interfaces:**
- Consumes: Task 5, `window_slot`.
- Produces:

```rust
// panel_windows.rs: the list keeps both kinds; its methods take `&WindowKey` instead of `PaneId`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WindowKey { Panel(PaneId), Session(String) }

// shell/session_windows.rs
/// What a session window has beside the App: `PromptInput`, `KeyRouter`, `MessagesView`.
struct SessionWindow { /* .. */ }
impl Shell {
    pub fn tear_off_session(&mut self, ctx: &egui::Context, id: &str, pointer: Option<egui::Pos2>);
    pub fn bring_session_back(&mut self, ctx: &egui::Context, id: &str);
}
// panels/status_bar.rs: state with the time, model, folder, and the message of a command
pub fn session_status_ui(ui: &mut egui::Ui, app: &App, palette: &Palette);
```

Decisions:
- The window draws, from the top: its title strip, `messages_body`, then `queue_ui` and `prompt_ui`, then `session_status_ui`. All of it between `enter_session` and `leave_session`, with no early return between them.
- First size 720 x 800, least size 420 x 320. The position rule is that of the panel windows.
- A session that is not stored yet is stored first (`ensure_session`).
- While the selected session has a window, the main transcript shows the note with its two buttons, and the prompt pane stays in place but is empty. Typing and pasting there changes no draft.
- Closing the window does not change which session is selected. `Bring All Tabs Back` includes session windows.
- The window closes when its session is closed, deleted or archived.
- `Shell::app()` between two frames is always the main window's: nothing stays entered.

- [ ] **Step 1:** Tests over the whole `Shell` with `FakeWindows`, expected to FAIL:
  - `three_sessions_in_three_windows`: each shows its own messages; the main window shows a fourth.
  - `the_main_window_shows_the_note`, `show_window_raises_it`, `bring_it_back_closes_it`.
  - `asking_again_raises_the_window`.
  - `typing_beside_the_note_goes_nowhere`: text, paste and Enter in the main window; the draft in the session window is unchanged.
  - `closing_keeps_everything`: draft, cursor, attachment and queue are there when the session is selected.
  - `a_deleted_session_closes_its_window`, `a_renamed_session_renames_its_window`.
  - `each_window_keeps_its_scroll_position_and_selection`.
  - `an_idle_window_asks_for_no_redraw`: a repaint delay of at least one second.
- [ ] **Step 2:** Implement. **Step 3:** Run `cargo nextest run -p codemason-gui`. Expected: PASS. Commit `feat: a session can have a window of its own`.

## Pull request C

### Task 9: Keys and commands in a session window

**Files:** Modify `src/shell/session_windows.rs`, `src/shell/input.rs`, `src/shell/actions.rs`, `src/shell/panel_windows.rs`; test `tests/test_session_windows_keys.rs`.

- The window prepares its prompt and routes its keys as `draw_frame` does for the main one, with its own `PromptInput` and `KeyRouter`: move the shared part of `draw_frame` into one function that takes both.
- After `leave_session` the window takes the main requests and runs them. An outcome that shows something raises the main window. While that is not drawn, the request still runs, and the main window is called for once (`go_on_without_main`).
- The window that has the focus is told to app-core with `note_focused_window` in every pass.
- The session list never takes keys typed in a session window.
- The Sandboxes dialog selects a session (`App::sandbox_open_session`): from a session window that changes the main window, as `/session switch` does.

- [ ] **Step 1:** Tests, expected to FAIL: `enter_sends_in_its_own_session`, `escape_stops_only_its_own_turn`, `the_queue_menu_and_history_work_in_a_window`, `the_slash_menu_opens_in_its_window_only`, `a_theme_command_works_for_all_windows`, `session_switch_changes_the_main_window` (it is raised, and the window keeps its session), `alt_l_shows_the_log_of_the_main_window_for_this_session`, `a_command_runs_while_the_main_window_is_minimized` (one attention request), `ctrl_down_moves_the_selection_of_the_main_window`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: the whole prompt works in a session window`.

### Task 10: Questions and dialogs

**Files:** Modify `src/dialogs/mod.rs`, `src/shell/overlays.rs`, `src/shell/session_windows.rs`, `src/shell/panel_windows.rs`; test `tests/test_session_windows_dialogs.rs`.

**Interfaces - Produces:**

```rust
/// The question of the current session: permission, rollback offer or force-cleanup.
pub fn session_question(app: &App) -> Option<ActiveDialog>;
/// The dialog that exists once in the app; the questions of a session do not hide it.
pub fn app_dialog(app: &App) -> Option<ActiveDialog>;
```

`active` stays, built from the two in today's order.

Decisions:
- The `Shell` keeps `dialog_home: Option<WindowKey>` (`None`: the main window). It is set when a dialog or an overlay appears during a pass, or a command, of a session window, and cleared when it closes. A dialog that comes up by itself opens in the main window.
- The home window draws the dialog with its session entered, so that the choice applies to it. If the window closes, the dialog moves to the main window.
- Every other window is dimmed and takes no key. Its note says `Waiting for an answer in "<title of the home window>"`; for the main window the text of part 1 stays. A click on it raises the home window.
- `session_question` is drawn in the session's own window and blocks only that. The force-cleanup question belongs here as well: the spec does not name it, but it is about one session.
- The answer delay that keeps typed keys from answering a new question (`answer_guard`, `permission_clock`) counts per window.
- The result of `/research open` opens in the window that asked.

- [ ] **Step 1:** Tests, expected to FAIL: `a_permission_blocks_only_its_window` (typing goes on in the others), `y_in_another_window_answers_nothing`, `the_model_picker_opens_in_its_window_and_sets_its_model`, `the_other_windows_are_dimmed_and_name_the_home`, `closing_the_home_moves_the_dialog`, `a_permission_does_not_hide_a_dialog_elsewhere`, `a_question_and_a_plan_are_answered_in_the_window`, `a_key_typed_before_the_question_was_seen_does_not_answer_it`, `quit_asks_in_the_window_where_it_was_typed`.
- [ ] **Step 2:** Implement; the matches on `ActiveDialog` stay exhaustive. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: questions and dialogs open in the window they belong to`.

### Task 11: Files, the editor and the clipboard

**Files:** Modify `src/platform/files.rs`, `src/platform/clipboard.rs`, `src/external_edit.rs`, `src/dialogs/context_menu.rs`, `src/shell/background.rs`, `src/shell/session_windows.rs`; test `tests/test_session_windows_files.rs`.

- A request for a file dialog carries the id of its session, and starts in the folder of that session. The answer goes to that session; if it is closed, nothing is attached and the log says so. `New project` and `New session` stay with the main window.
- Pasting (Ctrl+V, Ctrl+Shift+V, Alt+V, the context menu) and copying act on the window that has the keyboard.
- `/editor` locks only the prompt of its session. In a second window it says `[warn] the external editor is already open`.
- **New, in the main window too:** files dropped on a window are attached as the `+` menu attaches them: an image as an image, another file as an `@` reference, a folder by its name. Nothing is attached beside the note or under a dialog.

- [ ] **Step 1:** Tests, expected to FAIL: `a_chosen_file_goes_to_the_window_that_asked` (the selection changes while the dialog is open), `a_file_for_a_closed_session_is_not_attached`, `a_pasted_image_lands_in_the_focused_window`, `paste_from_the_menu_lands_in_its_window`, `the_editor_locks_one_prompt`, `a_dropped_image_is_attached` (main and session window), `a_drop_under_a_dialog_does_nothing`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: attach, paste and edit in the window that asked`.

### Task 12: Tearing the transcript off

**Files:** Modify `src/dock.rs`, `src/dock_tabs.rs`, `src/shell/dock_view.rs`, `src/shell/actions.rs`, `crates/codemason-app-core/src/shortcuts.rs`; tests `tests/test_tab_tear_off.rs`, `crates/codemason-app-core/tests/test_panel_windows.rs`.

- Dragging `Transcript` outside, `Move to own window` in its menu, and the palette entry `Move Transcript to Own Window` (`window.transcript`, no default key) open the window of the selected session. The tab stays.
- Inside the window the tab cannot be moved, as today. Its menu has this one entry.
- While the note is shown, all three raise the window instead.
- The title of the window changes to `(answer needed)` for a permission, question, plan, rollback offer or force-cleanup, also while the main window is not drawn (`retitle`).

- [ ] **Step 1:** Tests, expected to FAIL: `the_transcript_can_be_dragged_out_and_its_tab_stays`, `the_menu_and_the_palette_do_the_same`, `the_title_says_that_an_answer_is_needed` (for each of the five, and gone after the answer). As a guard, PASS before and after: `the_transcript_cannot_be_moved_inside`.
- [ ] **Step 2:** Implement. **Step 3:** Run both crates' tests. Expected: PASS. Commit `feat: tear the transcript off`.

### Task 13: Speed, documents and the whole check

**Files:** Modify `benches/bench_session_windows.rs`, `SPEC.md` (section 6.1d), `GUI-QUICKSTART.md`, `QUICKSTART.md`, `CHANGELOG.md`, `docs/NEWUI.md`, and the spec's status line, its table of commands (`/triggers`, `/log`) and its list of questions (force-cleanup).

- [x] **Step 1:** Change the bench to the real `Shell` with four session windows. Expected: under 16 ms per frame. Write the figure below. If it is over, find the cause before anything else is changed.

Measured 2026-12-27, release build, 11th Gen Intel Core i7-1165G7 @ 2.80GHz, three runs of 107 frames for each case, load average 0.2 to 3.5 around them. A frame is the main window, with a fifth session of 1,000 messages, and then every session window, with the swap of its session:

| Session windows of 1,000 messages | Median | 95% | Slowest |
| --- | --- | --- | --- |
| None, the selected session streaming | 2.0 to 2.1 ms | 2.8 ms | 3.3 ms |
| 1, streaming | 2.6 ms | 3.3 to 3.4 ms | 5.1 ms |
| 4, one streaming | **4.2 to 4.3 ms** | 4.9 to 5.0 ms | **5.9 ms** |
| 4, nothing changing | 3.5 ms | 3.7 to 3.8 ms | 4.1 ms |

So the limit of 16 ms holds for a reply of an ordinary length: the streamed one is cut back once it has grown by 4,000 bytes (`STREAM_LIMIT`). It is rendered as a whole each time, at most every 33 ms, so the cost of a frame grows with it. With a reply of 32 to 36 KB, three more runs of 107 frames on the same computer, load average 1.2 to 2.7 around them:

| Session windows, a reply of about 32 KB streaming | Median | 95% | Slowest |
| --- | --- | --- | --- |
| None, in the selected session | 13.2 to 13.5 ms | 14.8 to 15.6 ms | 19.8 ms |
| 1 | 13.7 ms | 15.3 to 16.1 ms | 20.5 ms |
| 4, in one of them | 15.5 to 15.6 ms | 16.9 to 17.3 ms | 21.9 ms |

There the limit does not hold for the slower frames, also without any session window: about 11 ms are the long reply itself, and four windows add 2 to 2.5 ms, as they do with a short one. Nothing was changed for that. In the same runs the four rows above were 2.2, 2.7, 4.4 to 4.5 and 3.6 to 3.7 ms in the median, the slowest frame 6.7 ms.

The figures contain the accessibility tree, which the harness needs and the app builds only for a screen reader. They leave out tessellation and painting. The transcripts alone (the cases of Task 2): 0.46 to 0.48, 1.03 to 1.08 and 0.75 to 0.79 ms.

Measured beside it:

- The copy of the layer list (`note_layers`): 0.13 microseconds in a pass, with one visible layer. It does not matter.
- Opening a window, on the UI thread, once: 1.3 ms in the folder of the main window (git), 20 to 21 ms in another project of 10,000 files (at most 25 ms). With the first frame of the window: 6.4 and 26 ms. The files were in the cache of the system; a cold or a network disk was not measured.
- An app at rest with four windows asks for no frame in a minute of egui's time (`an_app_with_four_idle_windows_draws_nothing`), with the session list hidden, no workflow run shown and without a blinking cursor. Otherwise windows in which nothing changes are redrawn, although the app is idle, so the global constraint is not met there: every frame of the main window redraws all session windows (`wake_panel_windows`), which is the 3.5 ms of the row "nothing changing". Such frames come twice a second while the cursor blinks in the main window, every 20 seconds while the session list is shown (it looks for pull requests), and every 3 seconds while the Workflow tab shows a run. In a session window with the keyboard, the cursor redraws only that window. This stays as it is.
- [x] **Step 2:** Write the documents. Run `python3 scripts/check-doc-links.py`. Expected: `doc links ok`.
- [ ] **Step 3:** Run, output to files in `target/temp/`: `cargo fmt --check`; clippy, rustdoc and the dead-code lint with the flags that CI uses; the `scripts/check-*` guards; `cargo test --workspace --doc`; `cargo nextest run --workspace --features codemason-tools-extended/test-ssrf-bypass --no-fail-fast`. Expected: all clean. Commit `docs: sessions in windows of their own`.
- [ ] **Step 4:** By hand, by the user, on GNOME with Wayland, before the pull request:
  1. Tear three sessions off, put them on another monitor, and let two of them work at once. Is typing quick in the third?
  2. Minimize the main window. Do the others go on, and does `/session new` in one of them make the main window ask for attention?
  3. Let a session ask for a permission while you type in another window. Does your typing stay where it is?
  4. Attach a file by menu, by paste and by dropping it in a session window.
  5. Close a window with a half-written prompt, and select that session. Is the prompt there?

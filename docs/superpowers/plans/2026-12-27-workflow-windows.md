# Workflow Windows Implementation Plan (tear-off tabs, part 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person tears one workflow after another off into windows of their own, and edits, runs and watches each of them there.

**Architecture:** The `App` keeps one current workflow in the fields it has today (`workflow_editor`, `workflow_pane`, `workflow_side`). At rest that is the one of the main tab. A window makes its workflow the current one while it draws, takes input or adopts a result, and puts the main one back afterwards, as session windows do with their session. The selected session does not change for that: a torn-off workflow remembers the session and folder it had. The windows are egui deferred viewports that borrow the one `Shell`.

**Tech Stack:** Rust 2024, the egui/eframe 0.37 fork, craft-ui docking, tokio, egui_kittest, cargo nextest.

**Spec:** [`docs/superpowers/specs/2026-12-24-tear-off-tabs-design.md`](../specs/2026-12-24-tear-off-tabs-design.md), "Part 3: workflow windows", "Tearing off and bringing back", "How it is built", "Speed".

It is one pull request. Tasks 1 to 5 change nothing that a person sees.

## Decisions that the spec leaves open

The user approves these with the plan.

| Case | Decision |
| --- | --- |
| A question of a torn-off workflow (unsaved changes, file changed, start a run, cancel a run) | It is asked in the window of that workflow and blocks only that. One of the main tab still blocks every window, as today |
| The session of a torn-off workflow is closed | The window stays, and editing and saving go on. Starting a run is refused: `The session of this workflow is closed, so nothing was started.` |
| `Bring All Tabs Back` | The workflow torn off last comes back if the main tab is empty. The other workflow windows stay open: they would have to be closed. The status line says how many |
| `Alt+2` and `Go to Workflow` | Always the main tab, which is always there now |
| Quitting with one unsaved workflow, in the main tab | As today. In every other case one question names all of them, with `Save all`, `Discard all` and `Cancel` |
| A title while the workflow asks something | `(answer needed)` is added, as for a session |

50 GUI tests of parts 1 and 2 use the Workflow tab in or beside a window, and those that expect it to leave the main window no longer fit the approved design. Only they may be changed, for exactly this reason, and Task 6 lists each one.

## Global Constraints

- Tearing `Workflow` off leaves a new, empty `Workflow` tab in the main window. Each workflow has its own file or run, undo history, zoom, selection and questions, and keeps them when it moves between the tab and a window.
- Never lose a workflow change because a window was closed. Never start a run in another session or folder than the ones of its window. Only a person approves a step.
- A file is open for editing once. A run can be shown in several windows.
- Texts, exactly: the title `codemason - <workflow>`, with `*` directly after the name for unsaved changes, then ` (answer needed)` while it asks something; `codemason - Workflow` when nothing is open.
- Drawing and typing read no files. An idle app with workflow windows draws nothing, except for the reads that a shown run already makes every 3 seconds.
- Not included: reopening windows after a restart, dragging a window back, splitting a window, the terminal frontend.
- `cargo fmt` after every `.rs` edit; clippy without warnings; `///` docs; ASCII only; no new `unsafe`; no production `.unwrap()` or `.expect()`; no new crate in the lockfile.
- Tests go in `tests/test_*.rs`, with a `mod` line in `tests/all.rs`. They write only under `target/temp/` or a temporary directory. No existing assertion is weakened; only the tests that Task 6 lists may change. Every new test is seen to fail without its change.
- Material components (`codemason_gui::material`) before plain egui widgets.

## Facts the tasks rely on

Read in the code at `fec13c74`.

- `WorkflowEditor` and `WorkflowPane` are boxed fields of `App`. Each holds its own background work (`work`, `slot`, `action`). The housekeeping pass adopts it (`poll_workflow_editor`, `poll_workflow_action`, `refresh_workflow_pane`).
- Dropping a `RunningAction` or a committed `Work` (a save or a start) does not stop it, but its result is lost: a run that continues would have no session to ask in.
- Both sides find their folder with `App::branch_directory()` and `workflow_service()`, which is that of the selected session. `ensure_session()` makes one for the selected view.
- `SessionOrigin` (`app/session_origin.rs`) names a session also before it is stored.
- `workflow_question()` is one of `open_dialogs()`, which block every window but the home of the dialog.
- What the workflow panels keep in egui's memory has fixed ids (`Id::unique`), and that memory is shared by all windows. The focus is kept per window.
- The shell knows the torn-off workflow as `WindowKey::Panel(PaneId::Workflow)`, and its pane leaves the dock.

## Review Focus

1. **A window is closed while its workflow is being saved, or its run started or continued:** the work ends, and the run still asks in its session. Tested in Tasks 3 and 4.
2. **Another session is selected, in another folder, before `Run` is pressed in a window:** the run uses the window's folder and session. Tested in Task 2.
3. **The same file is opened by two names or paths, or twice at once:** one window has it, and nothing that was open is closed for it. Tested in Task 4.
4. **Keys typed when a question comes up in a workflow window:** they answer nothing, there or elsewhere. Tested in Task 7.
5. **Quitting with several unsaved workflows, and one save fails:** the app stays open, and that window says why. Tested in Task 5.

---

### Task 1: Split `shell/panel_windows.rs`

**Files:** Modify `crates/codemason-gui/src/shell/panel_windows.rs` (742 lines), `src/shell.rs`; create `src/shell/windows.rs`, `src/shell/tab_menu.rs`.

Only moves; visibility becomes `pub(super)` where needed.

| File | Gets |
| --- | --- |
| `windows.rs` | What all windows share: `ClosedWindow`, `bring_all_back`, `in_main_window`, `raise_main_from_window`, `panel_windows`, `title_of`, `retitle_session_windows`, `wake_panel_windows`, `follow_panel_windows`, `go_on_without_main`, `follow_dialogs`, `draw_window`, `has_acted`, `is_typed`, `waiting_note` |
| `tab_menu.rs` | `open_own_window`, `show_tab_menu`, `take_tab_menu_keys` |
| `panel_windows.rs` | Keeps what is about the panes |

- [ ] **Step 1:** Move the functions. No body changes.
- [ ] **Step 2:** Run `timeout 1500 cargo nextest run -p codemason-gui --build-jobs 4 --no-fail-fast` and clippy. Expected: the same number of tests as before, all PASS. No test file changes.
- [ ] **Step 3:** Commit `refactor(gui): split what all windows share from the panel windows`.

### Task 2: Several workflows in the App

**Files:** Create `crates/codemason-app-core/src/app/workflow_windows.rs`, `tests/test_workflow_windows.rs`; modify `src/app.rs`, `src/app/state.rs`, `src/app/init.rs`, `src/app/workflow_editor.rs`, `src/app/workflow_pane.rs`, `src/app/slash/workflow.rs`, `src/app/pending.rs`, `tests/all.rs`.

**Interfaces - Produces:**

```rust
/// Which workflow: that of the main tab, or of a window. It moves with the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkflowId(u64);

impl App {
    /// The workflow that is current: that of the main tab, unless one is entered.
    pub const fn workflow_id(&self) -> WorkflowId;
    /// Those that have a window, in the order in which they got it.
    pub fn workflow_windows(&self) -> Vec<WorkflowId>;
    /// Give the workflow of the main tab a window, and the main tab an empty one.
    pub fn open_workflow_window(&mut self) -> WorkflowId;
    /// Make the workflow of a window the current one. `None` when it has no window, or
    /// another one is entered.
    pub fn enter_workflow(&mut self, id: WorkflowId) -> Option<EnteredWorkflow>;
    /// Put the main tab's workflow back.
    pub fn exit_workflow(&mut self, entered: EnteredWorkflow);
    /// The folder of the current workflow: its window's, or `branch_directory()`.
    pub(super) fn workflow_folder(&self) -> PathBuf;
}
```

- The first main tab has the id 0; an id is never used again.
- A window keeps `home: (SessionOrigin, PathBuf)`, taken from the selected session when it is torn off.
- `workflow_service()` and every `branch_directory()` in the two workflow files and in `pending.rs:194` use `workflow_folder()`.
- The start of a run and an action use the home session as starter and viewer. A home without an id is stored by `ensure_session()`, through `with_origin`. A closed one refuses the start, with the text of the table above. An action on a run goes on without it, as today when the viewer is closed.

- [ ] **Step 1:** Tests, expected to FAIL: `tearing_off_leaves_an_empty_workflow` (document, undo, selected step and side move along; the main tab has none), `two_windows_and_the_tab_keep_their_own_state`, `a_run_starts_in_the_session_and_folder_of_its_window` (another session in another folder is selected before `Answer::Start`), `a_run_does_not_start_when_its_session_is_closed`, `a_window_from_a_session_that_is_stored_later_starts_its_run_there`, `an_entered_workflow_cannot_be_entered_twice`.
- [ ] **Step 2:** Implement. **Step 3:** Run `timeout 1500 cargo nextest run -p codemason-app-core --build-jobs 4 -E 'test(workflow)'`. Expected: PASS. Commit `feat: the App can hold several workflows`.

### Task 3: Work and events reach every workflow

**Files:** Modify `src/app/workflow_windows.rs`, `src/app/housekeeping.rs`, `src/app/pending.rs`, `src/app/workflow_tab.rs`, `src/app/slash/workflow.rs`, `src/app.rs` (`workflow_work_is_done_for_tests`); test `tests/test_workflow_windows.rs`.

**Interfaces - Produces:**

```rust
impl App {
    /// Take the request of a workflow with a window to come to the front, if there is one.
    pub fn take_workflow_window_request(&mut self) -> Option<(WorkflowId, WorkflowTabRequest)>;
    /// The title of the window of a workflow.
    pub fn workflow_window_title(&self, id: WorkflowId) -> String;
}
```

- The three polls, `has_pending_work`, `next_periodic_due` and the test hook go through the main workflow and those of all windows. A window always counts as shown.
- `on_workflow_run_updated` sets `read_again` in every pane and calls both `note_run_end` for every workflow. `continuing_viewer` asks every pane.
- `workflow_tab_notice` counts an approval as seen when any window shows its run.
- The title is about the side that is shown: the file, or the workflow of the run.
- `leaving: Vec<...>` holds a workflow without a window until its save, start or action has been adopted.

- [ ] **Step 1:** Tests, expected to FAIL: `a_save_in_a_window_is_adopted_while_the_main_tab_is_current`, `an_event_refreshes_every_window_that_shows_the_run`, `an_action_of_a_window_that_was_closed_still_links_its_run`, `the_title_names_the_workflow_and_its_state` (file, `*`, question, run, nothing), `an_approval_shown_in_a_window_is_not_announced_in_the_tab`, `a_started_run_opens_in_the_window_of_its_editor`. As a guard, PASS before and after: `a_hidden_main_tab_reads_nothing`.
- [ ] **Step 2:** Implement. **Step 3:** Run the filter of Task 2. Expected: PASS. Commit `feat: background work for every workflow`.

### Task 4: Opening once, and closing

**Files:** Modify `src/app/workflow_editor.rs`, `src/app/workflow_windows.rs`, `src/app/slash/workflow.rs`; test `tests/test_workflow_windows.rs`.

**Interfaces - Produces:**

```rust
/// What became of a workflow whose window a person wants to close.
pub enum WorkflowClosing {
    /// It is in the main tab now.
    BackInMain,
    /// It is closed.
    Closed,
    /// The window stays: something is asked in it, or is being saved.
    Asks,
}
impl App {
    pub fn close_workflow_window(&mut self, id: WorkflowId) -> WorkflowClosing;
}
```

- **Opening a file** looks for it before the present document is left, so that nothing is asked or closed for a file that another window has: a `Read` task resolves the name, and the canonical path is compared with that of every open document, also of a new file. If another one has it, that one gets a request to come to the front, with the keyboard, and the asking one stays as it is. The check is made again when the document is adopted, because two can be opened at once: the later one shows the first.
- `/workflow view <run>` asks the window that shows this run to come to the front, else the main tab shows it. Without a run, and for `/workflow run`, it is the main tab.
- **Closing:** the main tab is empty when it has no document, no question, no work but a list or a lookup, no action, and no run that a person has opened. Then the workflow moves there with its id. Else `Next::CloseWindow` leaves the document as `Next::Close` does: at once, after a running save or start, or after `Question::Unsaved`. `Cancel` keeps the window. The dialog says `before you close its window`.
- A workflow with nothing open is closed without a move.

- [ ] **Step 1:** Tests, expected to FAIL: `a_file_that_is_open_elsewhere_is_shown_there` (the asking tab has unsaved changes, and is asked nothing), `a_link_to_an_open_file_is_the_same_file` (unix only), `two_opened_at_once_end_in_one`, `a_new_name_that_is_open_elsewhere_is_shown_there`, `view_goes_to_the_window_that_has_the_run`, `a_closed_window_gives_its_workflow_back` (undo still works, the id is the same), `with_a_full_main_tab_closing_asks_about_changes` (each of the three answers), `closing_waits_for_a_running_save`, `a_failed_save_keeps_the_window`.
- [ ] **Step 2:** Implement. **Step 3:** Run the filter of Task 2. Expected: PASS. Commit `feat: a workflow file is open once, and comes back when its window closes`.

### Task 5: Quitting asks once

**Files:** Create `src/app/quit_workflows.rs`; modify `src/app/quit.rs`, `src/app/workflow_editor.rs`, `src/app/app_dialog.rs`, `src/app/state.rs`; test `tests/test_quit_workflows.rs`, `tests/all.rs`.

**Interfaces - Produces:**

```rust
/// The question about all workflows with unsaved changes, before quitting.
pub struct QuitWorkflows {
    /// Their names, the main tab first, then in the order of the windows.
    pub names: Vec<String>,
    /// Whether they are being saved. It takes no other answer meanwhile.
    pub is_saving: bool,
}
pub enum QuitWorkflowsAnswer { SaveAll, DiscardAll, Cancel }
impl App {
    pub fn quit_workflows(&self) -> Option<&QuitWorkflows>;
    pub fn answer_quit_workflows(&mut self, answer: QuitWorkflowsAnswer);
}
```

- `request_quit` waits for every running save and start. If only the main tab has something to ask about, it is today's `Next::Quit`. Else `QuitWorkflows` opens, as `AppDialog::QuitWorkflows` in the window where quitting was asked for.
- `SaveAll` saves each, and the quit confirmation follows when all are saved. If one fails, or its file has changed, the quit ends, the others stay saved, and that workflow comes to the front with its reason or question.
- `DiscardAll` records what the person agreed to lose for each (`discarded`), so a later edit is asked about again.
- `quit_confirm_accept` and `quit_confirm_cancel` go through all workflows.

- [ ] **Step 1:** Tests, expected to FAIL: `quitting_names_every_unsaved_workflow_once`, `save_all_saves_each_and_then_asks_to_quit`, `a_failed_save_stops_the_quit_and_shows_its_window`, `discard_all_is_asked_again_after_an_edit`, `quitting_waits_for_a_run_that_is_being_started_in_a_window`, `an_unsaved_window_alone_is_named`. The existing quit tests are the guard: PASS, unchanged.
- [ ] **Step 2:** Implement. **Step 3:** Run `-E 'test(workflow) + test(quit)'` for the crate. Expected: PASS. Commit `feat: quitting asks once about all workflows`.

### Task 6: The windows

**Files:** Create `crates/codemason-gui/src/shell/workflow_windows.rs`, `src/workflow_slot.rs`, `tests/test_workflow_windows_gui.rs`; modify `src/panel_windows.rs`, `src/dock.rs`, `src/shell.rs`, `src/shell/{windows,panel_windows,tab_menu,dock_sync,dock_view,actions,main_requests,input,dialog_home}.rs`, `src/panels/workflow.rs`, `src/panels/workflow_canvas.rs`, `src/panels/workflow_editor.rs`, `src/panels/workflow_editor/{keyboard,settings}.rs`, `src/panels/workflow_editor/settings/ids.rs`, `tests/support/panel_windows.rs`, `tests/all.rs`.

**Interfaces - Produces:** `WindowKey::Workflow(WorkflowId)`; `Shell::tear_off_workflow(&mut self, ctx, pointer: Option<Pos2>)`; `workflow_slot::note(ctx, WorkflowId)` for the window being drawn, and `workflow_slot::workflow_slot(ctx, Id) -> Id`, which leaves the id as it is for workflow 0.

- `PaneId::Workflow` no longer leaves the dock: `can_tear_off` is false and `can_ask_for_window` true, as for the transcript. Unlike that tab it can still be moved inside the main window. Drag, menu and palette open the window of what the tab shows.
- A selected session that is not stored yet is stored first (`ensure_session`), as `tear_off_transcript` does. It would be dropped when another one is selected, and the window could start no run. If that fails, the window opens all the same.
- What the panels remember about a document or a question by its number (`document_number()`, `Asked::number`) is remembered by `workflow_id()` too: the numbers count per workflow.
- Every fixed id of the workflow panels, the scroll and text-field states included, goes through `workflow_slot`, so that zoom, selection and typed text stay with the workflow when it moves.
- `workflow_call` is kept for each window. A window's frame enters its workflow, draws the title strip and `workflow_tab_ui`, routes keys as the panel window did, and exits it.
- A window's request comes to the front if the person asked, else it calls for attention. This works while the main window is not drawn, as do the title and closing.
- `Bring All Tabs Back` and `Alt+2` are as in the table of decisions.

- [ ] **Step 1:** List the tests of part 1 that say the Workflow tab leaves the dock, with the reason for each, in the task report. In a test over several panes, only the `Workflow` case moves to a test of its own, with the new expectation. The rest of the assertions stays word for word.
- [ ] **Step 2:** Tests, expected to FAIL: `two_workflows_are_torn_off_one_after_the_other` (drag, menu and palette), `each_window_keeps_its_zoom_and_selection`, `typing_in_one_changes_only_that_one`, `undo_acts_in_the_window_with_the_keyboard`, `closing_brings_it_back_with_its_zoom`, `the_title_follows_a_rename_and_a_change`, `a_window_comes_to_the_front_for_a_file_that_it_has`, `bring_all_back_leaves_workflows_that_would_be_closed`, `a_window_goes_on_while_the_main_one_is_minimized`, `idle_workflow_windows_draw_nothing`, `selecting_a_session_changes_only_the_main_tab`, `a_workflow_torn_off_in_a_new_session_can_still_run_after_another_is_selected`.
- [ ] **Step 3:** Implement. **Step 4:** Run the crate's tests. Expected: PASS. Commit `feat: workflows in windows of their own`.

### Task 7: Questions in the windows

**Files:** Create `crates/codemason-gui/src/dialogs/quit_workflows.rs`; modify `src/dialogs/mod.rs`, `src/dialogs/overlay.rs`, `src/dialogs/workflow_editor.rs`, `src/dialogs/workflow_cancel.rs`, `src/shell/workflow_windows.rs`, `src/shell/overlays.rs`; tests `tests/test_workflow_windows_gui.rs`, `tests/test_material_dialogs.rs`.

- In the window of a workflow, `workflow_editor::show` and `workflow_cancel::show` draw its own questions. The cancel question is kept per window, and one in a window is no `Overlay`, so neither blocks another window.
- While a dialog has its home elsewhere, the window is dimmed as every other one, and its question waits.
- What was typed or clicked before a question was drawn answers nothing (`Front`, as in `entered_session_ui`), and a held key neither (`drop_held_keys`).
- `quit_workflows` is a Material dialog with the names as a list that scrolls, and `Save all`, `Discard all` and `Cancel`. `Escape` cancels. The matches on `ActiveDialog` stay exhaustive.

- [ ] **Step 1:** Tests, expected to FAIL: `a_question_blocks_only_its_window` (typing goes on in the main prompt and in a second workflow window), `a_key_typed_before_the_question_was_seen_does_not_answer_it`, `start_in_a_window_asks_there_and_starts_there`, `cancel_run_is_asked_in_its_window`, `closing_with_changes_asks_in_the_window` (`Cancel` keeps it), `quit_names_all_in_the_window_that_asked`, `a_window_with_a_question_waits_for_a_dialog_elsewhere`.
- [ ] **Step 2:** Implement. **Step 3:** Run the crate's tests. Expected: PASS. Commit `feat: a workflow asks in its own window`.

### Task 8: Documents and the whole check

**Files:** Modify `SPEC.md` (6.1d, a new 6.1f), `GUI-QUICKSTART.md`, `QUICKSTART.md`, `README.md` (its line about windows), `CHANGELOG.md`, `docs/NEWUI.md`, `STATS.md`, and the status line of the spec.

- [ ] **Step 1:** Write the documents. Run `python3 scripts/check-doc-links.py`. Expected: `doc links ok`.
- [ ] **Step 2:** The final review of the whole branch, its fixes, and the merge of `main` come first, so that the check runs on what is pushed. Then run, output to files in `target/temp/`: `cargo fmt --check`; clippy, rustdoc and the dead-code lint with the flags that CI uses; the `scripts/check-*` guards; `cargo test --workspace --doc`; `cargo nextest run --workspace --features codemason-tools-extended/test-ssrf-bypass --no-fail-fast`. Expected: all clean. Commit `docs: workflows in windows of their own`.
- [ ] **Step 3:** By hand, by the user, on GNOME with Wayland, before the pull request:
  1. Open a workflow and drag its tab out. Open a second one in the main window and drag it out too. Does each keep its own zoom, selection and undo?
  2. Select another session, and press `Run` in one of the windows. Does it ask there, and do its permission requests come up in the session it was torn off from?
  3. Open a file that already has a window. Does that window come up, or ask for attention?
  4. Change both workflows, then quit. Are both named in one question?
  5. Close one window while the main tab is empty, and the other while it is not. Is anything lost?

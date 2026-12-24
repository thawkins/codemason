# Tear-off Tabs, Part 1: Single Tabs - Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person can put `Workflow`, `Diff`, `Context`, `Auto-fix`, `Log`, `Tasks` and `Memory` each in a window of its own, and closing the window puts the tab back.

**Architecture:** The shell keeps a list of panel windows and draws each one in the main window's pass with `Context::show_viewport_immediate`, because the `App` cannot be shared between threads. A torn-off pane leaves the dock layout through the existing hide path, which remembers its place, so bringing it back is the existing show path. The docking library reports a drop outside through `DockContent::resolve_drag`.

**Tech Stack:** Rust 2024, egui/eframe 0.37 (immediate viewports), craft-ui docking, craft-window, egui_kittest, cargo nextest.

**Spec:** `docs/superpowers/specs/2026-12-24-tear-off-tabs-design.md` (approved 2026-12-24), "Tearing off and bringing back" and "Part 1". Read it with this plan. Parts 2 and 3 are not in this plan.

## Global Constraints

- No new dependency, no new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, ASCII only.
- Never lose a draft or a workflow change because a window was closed. Never change or send the prompt's draft with a key typed in a panel window.
- The windows are not opened again after a restart; their tabs are back in the main window.
- `Sessions`, `Prompt`, `Queue` and `Transcript` cannot be torn off in this part.
- `PaneId::permissions()` keeps what it returns today; `test_dock.rs` is its contract. Never weaken an existing assertion.
- GUI from `codemason_gui::material` and `Palette::m3`.
- Exact texts: `Move to own window` (tab menu); `Let go to open in its own window` (drag label); `Waiting for an answer in the main window` (dimmed window).
- Tests live in `crates/<crate>/tests/`, one `test_*.rs` per unit, added to that crate's `tests/all.rs`. Tests write only under `target/temp/` or a temp dir; tests touching env or cwd take `crate::global_env_lock()`.
- See each new test fail before the code makes it pass.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'` per task, not the workspace. Capture long output in a file under `target/temp/`.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` clean before each commit.
- Commit locally on `claude/tear-off-tabs` only. Do not push.

## Review Focus

1. **A person types in a panel window while a permission request is open.** `y`, `a` or `n` must not answer it. Test in Task 4.
2. **Enter or Delete in the Memory window while the prompt holds a draft.** The draft is neither sent nor changed. Test in Task 4.
3. **A right-click in a panel window at the coordinates of the main window's tab strip or transcript.** It belongs to the panel window. Test in Task 1.
4. **The shortcut of a torn-off panel is pressed twice, with another panel in front in the main window.** Both presses raise the window; the main window's panel stays. Test in Task 4.
5. **The app is closed while tabs are torn off.** On the next start every tab is in the main window at its old place. Test in Task 3.

## Facts to build on

- Focus is kept per viewport by egui, but `ctx.data` and plugins are shared by all windows, and `cumulative_frame_nr()` counts per viewport. A record that stores a frame number is wrong as soon as two windows write it.
- `show_viewport_immediate` embeds in the parent while `ctx.embed_viewports()` is true, which is the default in `egui_kittest`. Tests need the renderer of Task 1.
- `winit` cannot focus a window on Wayland (`focus_window` is empty there); asking for attention works.
- `show_context_panel`, `show_autofix_panel`, `show_log`, `show_tasks_panel` and `show_memory` exclude each other. `show_memory` also sends Up, Down, Enter and Delete to the memory list. Context and Auto-fix refresh only while their flag is set.
- craft-ui names a tab's widget `Id::unique("codemason_dock").with(("tab", &pane))`; its own tests rely on it.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-gui/tests/support/windows.rs` (new) | Real separate windows in tests |
| `crates/codemason-gui/src/panels/keyboard_owner.rs`, `panels/workflow_tab/keyboard.rs` | Records per window |
| `crates/codemason-gui/src/dock_tabs.rs`, `dialogs/context_menu.rs` | Input hooks only for the main window; tab menu; drop outside |
| `crates/codemason-app-core/src/app/panel_windows.rs` (new) | Which panels are open in a window, so that they stay fresh |
| `crates/codemason-app-core/src/shortcuts.rs` | The palette actions |
| `crates/codemason-gui/src/panel_windows.rs` (new) | The list of windows: opening, raising, builder. No `Shell` |
| `crates/codemason-gui/src/shell/panel_windows.rs` (new) | `impl Shell`: drawing the windows, their keys, bringing back |
| `crates/codemason-gui/src/dock.rs`, `ribbon.rs`, `shell.rs` | Small hooks for the above |

---

### Task 1: Several windows can be tested, and share no input state

**Files:** Create `crates/codemason-gui/tests/support/windows.rs`, `crates/codemason-gui/tests/test_window_input.rs`; modify `tests/support/mod.rs`, `tests/all.rs`, `src/panels/keyboard_owner.rs`, `src/panels/workflow_tab/keyboard.rs`, `src/dock_tabs.rs`, `src/dialogs/context_menu.rs`.

**Interfaces - Produces (test support, used by all later tasks):**

```rust
/// Draws every immediate viewport as a window of its own, with its own input.
pub struct FakeWindows { /* Rc<RefCell<..>> */ }
impl FakeWindows {
    pub fn install(ctx: &egui::Context) -> Self;         // set_embed_viewports(false) + renderer
    pub fn open(&self) -> Vec<egui::ViewportId>;         // drawn in the last frame of the main window
    pub fn title(&self, id: ViewportId) -> String;
    pub fn push(&self, id: ViewportId, event: egui::Event);
    pub fn click(&self, id: ViewportId, label: &str);    // press and release in the middle of the node
    pub fn has_label(&self, id: ViewportId, label: &str) -> bool;
    pub fn ask_to_close(&self, id: ViewportId);          // ViewportEvent::Close in its next input
    pub fn set_focused(&self, id: ViewportId, focused: bool);
    pub fn commands(&self, id: ViewportId) -> Vec<egui::ViewportCommand>; // taken; ROOT too
}
```

The renderer (`Context::set_immediate_viewport_renderer`, thread-local) does what `render_immediate_viewport` in eframe's `wgpu_integration.rs` does without painting: build a `RawInput` with `viewport_id = ids.this`, the `viewports` map, a `screen_rect` of the builder's `inner_size` and the queued events, call `ctx.run_ui`, keep the `accesskit_update` and the commands. Commands sent to a window from the main pass arrive in the main pass's output, so record both.

- [ ] **Step 1:** Write the support and the test `windows_are_drawn_apart`: a main ui shows one window with a button; `open().len() == 1`, `has_label(id, "In the window")`, the main harness does not find that label, and `click` makes the button report a click. Run, expect PASS (this proves the support, not product code). Commit `test: draw immediate viewports as separate windows`.
- [ ] **Step 2:** Tests, expected to FAIL:
  - `a_control_in_one_window_does_not_hide_the_others_record`: the main ui draws a focused button and calls `keyboard_owner::register`, then a window registers its own; `keyboard_owner::holds_keyboard(main ctx)` stays `true` on the next frame, while the main window has drawn 20 frames more than the other.
  - `a_right_click_in_another_window_is_not_taken`: with `dock_tabs::set_strip` over (0,0)-(300,30) in the main window, a secondary click at (50,15) in the other window reaches a label there (`secondary_clicked()`), and one in the main window does not. The same with `context_menu::set_transcript_area`, and `take_transcript_right_click` returns `false` after the click in the other window.
- [ ] **Step 3:** Implement: `record_id()` becomes `record_id(ctx: &egui::Context) -> Id`, salted with `ctx.viewport_id()`; `owner_slot`, `request_slot` and `held_slot` in `workflow_tab/keyboard.rs` likewise. `StripMenuGuard::input_hook`, `TranscriptSelection::input_hook` and `TranscriptSelection::on_end_pass` return at once unless the viewport is `ViewportId::ROOT` (`input.viewport_id` in the hooks).
- [ ] **Step 4:** Run `-E 'test(test_window_input::) + test(test_workflow_tabs_gui::) + test(test_dialogs::) + test(test_dock_tab_counts::)'`. Expected: PASS. Commit `fix: keep keyboard and right-click records per window`.

### Task 2: app-core knows panels in windows, and the actions

**Files:** Create `crates/codemason-app-core/src/app/panel_windows.rs`, `crates/codemason-app-core/tests/test_panel_windows.rs`; modify `app/state.rs`, `app/init.rs`, `app/session_ops.rs` (the condition in `schedule_context_snapshot_refresh`, `push_log`'s spool, `spool_log_window_history`), `app/autofix.rs` (`refresh_autofix_panel`), `shortcuts.rs`, `tests/all.rs`.

**Interfaces - Produces:**

```rust
/// The side panels that a frontend shows in windows of their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelsInWindows { pub context: bool, pub autofix: bool, pub log: bool }
impl App {
    /// Call it in every frame. A panel that has just got a window is refreshed.
    pub fn note_panels_in_windows(&mut self, now: PanelsInWindows);
}
```

Actions, `keyless`, no default key: `window.workflow`, `window.diff`, `window.context`, `window.autofix`, `window.log`, `window.tasks`, `window.memory`, titled `Move <tab name> to Own Window`, and `window.bring_back`, titled `Bring All Tabs Back`.

- [ ] **Step 1:** Tests, expected to FAIL: `context_in_a_window_is_refreshed` (flag off, `context: true` noted: `session.context_refresh_inflight` is `true`; noting the same again starts no second one), `context_without_a_window_is_not_refreshed`, `autofix_in_a_window_is_read_at_the_fast_rate` (flag off, last read `AUTOFIX_PANEL_REFRESH` ago: a read starts with `autofix: true` and none with `false`), `every_panel_has_a_window_action` (the eight ids exist with exactly these titles and without a key).
- [ ] **Step 2:** Implement. The three conditions become "flag set or in a window".
- [ ] **Step 3:** Run `cargo nextest run -p codemason-app-core -E 'test(test_panel_windows::) + test(shortcut) + test(palette) + test(autofix)'`. Expected: PASS. Commit `feat: panels in windows of their own stay fresh`.

### Task 3: A tab opens in its own window, and comes back

**Files:** Create `src/panel_windows.rs`, `src/shell/panel_windows.rs`, `tests/test_panel_windows_gui.rs`; modify `src/lib.rs`, `src/shell.rs`, `src/dock.rs`, `src/ribbon.rs`, `tests/all.rs` (all in `crates/codemason-gui`).

**Interfaces:**
- Consumes: `FakeWindows`, `App::note_panels_in_windows`, the action ids of Task 2.
- Produces:

```rust
// dock.rs
impl PaneId { pub const fn can_tear_off(self) -> bool; }      // the seven panes of the Goal
pub fn set_flag(app: &mut App, pane: PaneId, shown: bool);     // the plain field; no effect for a pane without one

// panel_windows.rs
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TearOff { pub pane: PaneId, pub pointer: Option<egui::Pos2> }  // pointer in the main window's points
#[derive(Debug, Default)]
pub struct PanelWindows { /* Vec of windows in the order they were opened */ }
impl PanelWindows {
    pub fn contains(&self, pane: PaneId) -> bool;
    pub fn open(&mut self, ctx: &egui::Context, tear: TearOff);  // raises it when it is open
    pub fn raise(&mut self, ctx: &egui::Context, pane: PaneId);
    pub fn remove(&mut self, pane: PaneId);
    pub fn panes(&self) -> Vec<PaneId>;
}
pub fn viewport_id(pane: PaneId) -> egui::ViewportId;            // from_hash_of(("codemason_panel_window", pane))

// ribbon.rs
/// The strip of a panel window: title, caption buttons, empty part that moves it.
pub fn window_strip_ui(ui: &mut egui::Ui, palette: &Palette, title: &str, frame: &Frame);

// Shell
pub fn tear_off(&mut self, ctx: &egui::Context, tear: TearOff);
pub fn bring_back(&mut self, ctx: &egui::Context, pane: PaneId);
```

Decisions:
- The builder: title, `APP_ID`, `inner_size` 900x700 for `Workflow` and `Diff`, 480x640 for the others, least size 320x240, then `craft_window::policy::apply(builder, &frame)` as in `main_thread.rs`. The position is computed once in `open` and kept, so that later frames move nothing: main `inner_rect.min + pointer`, else main `outer_rect.min + (40, 40)`, and none when the desktop gives no rect (Wayland).
- Title: the title of the tab, with its count or notice. Move the building of titles out of `show_dock` into one function that both use. With `Frame::Native` draw no strip; else the strip and `title_bar::resize_edges`.
- `title_strip_ui` and `window_strip_ui` share one private function; the second has no quick access buttons.
- The bodies of the seven panes move out of `show_dock` into `panel_body(ui, app, pane, palette)` in `shell/panel_windows.rs`, used by the dock and the window. The workflow's `panel_fill` in a window is `surface_container_low`.
- `sync_dock` wants a pane in the layout when `pane_wanted` and not `contains`. A window is shown while its pane is in the list; `Diff` leaves the list when `diff_pane.shown` is false. Hiding the session list changes nothing.
- Tearing a flagged left panel off turns its flag off with `set_flag`. A left panel that came back is in front, and `tab_click_keys` is pushed for it, as after a click on its tab.
- Draw the windows at the end of the dock's `CentralPanel`, before the dialogs. A window whose `close_requested()` is true is brought back after the drawing.
- `note_workflow_tab_front(is_front || contains(Workflow))`. `workflow::follow_pointer` and `workflow_canvas::take_escape` run only with the context of the window that draws the pane.
- `run_action` handles the eight ids. `window.diff` without an open diff only sets the status line to `No diff is open`.

- [ ] **Step 1:** Tests in `test_panel_windows_gui.rs`, each over the whole `Shell` with `FakeWindows`, expected to FAIL:
  - `every_panel_opens_in_a_window_and_comes_back`: for each of the seven, `window.<pane>` gives one window with the tab's title; the pane is not in the layout; `ask_to_close` closes it and `layout().location(&pane)` equals the one before.
  - `other_panes_cannot_be_torn_off`: `tear_off` of `Messages`, `Prompt`, `Sessions`, `Queue` opens nothing.
  - `asking_again_opens_no_second_window`.
  - `hiding_the_sessions_keeps_the_window`: `Alt+S` leaves the `Log` window open.
  - `closing_the_diff_closes_its_window`: `CLOSE_DIFF` pressed in the window; the tab does not come back.
  - `an_unsaved_workflow_survives_both_ways`: change a name in the editor, tear off, change it again in the window, close it: both changes are in `app.workflow_editor`, undo steps too, and no question was asked.
  - `a_restart_has_every_tab_back`: tear `Workflow` and `Log` off, save the layout, load a new `Shell` from the file: no window, both tabs at their old place.
  - `bring_all_back_closes_every_window`.
  - `a_window_that_shows_nothing_new_asks_for_no_redraw`: the output of the `Tasks` window, after 20 frames, has a `repaint_delay` of at least one second.
- [ ] **Step 2:** Implement in the order: `dock.rs`, `panel_windows.rs`, `ribbon.rs`, `shell/panel_windows.rs`, `shell.rs`.
- [ ] **Step 3:** Run `-E 'test(test_panel_windows_gui::) + test(test_dock) + test(test_workflow_tabs_gui::) + test(test_ribbon)'`. Expected: PASS. Commit `feat: a tab can have a window of its own`.

### Task 4: Keys, shortcuts and dialogs with several windows

**Files:** Modify `src/shell.rs`, `src/shell/panel_windows.rs`, `src/panel_windows.rs`, `src/dialogs/mod.rs`. Test: `tests/test_panel_windows_keys.rs` (new, in `all.rs`).

**Interfaces - Produces:**

```rust
// dialogs/mod.rs
/// Whether what is in front of the main window also stops the panel windows.
pub fn blocks_panel_windows(ctx: &egui::Context, app: &App) -> bool;
```

It is `overlay_open(ctx)` or an exhaustive `match` on `active(app)`: `Permission`, `Rollback`, `ContextMenu` and `SessionMenu` do not block, everything else does.

Decisions, for each window before its pane is drawn:
1. `workflow_editor::take_pane_keys` and `diff::take_pane_keys` run with its context, for its own pane.
2. If `dialogs::is_in_front`, no key of this window goes to the `App`.
3. Else, if it has input and the session list has the keyboard, `sessions_sidebar_state::unfocus`, as a press outside the list does.
4. Then route with `Focus::Widget { has_selection }`, always as `keeps_draft`, with `esc_stops_turn = false`. Split the end of `route_keys` into a function that both use.
5. `Memory` only, when no control in its window has the focus: take plain Up and Down, and Enter and Delete only while `session.input` is empty, out of the input and send them through `handle_key` with `show_memory` set for that call. `show_memory` is off afterwards.
6. Actions without a key press (`view.*`, `window.*`, `prompt.editor`) are collected and run after the windows, with the main window's context.

Raising:
- `raise` sends `Minimized(false)` and `Focus`. If the window is not focused 0.3 s later, it sends `RequestUserAttention(Informational)` once and forgets the request. It asks for a repaint at that time.
- At the start of `sync_dock`: a torn-off panel whose flag is set is raised, its flag is turned off, and the flag that `left_tab_shown` names is set again, because the shortcut turned that one off.
- `bring_to_front` raises the window of a torn-off pane. `go_to_tab(Workflow)` and a workflow request with `gets_keyboard` also make the window call `keyboard::take` with its own context before it draws.
- The main window is raised when keys or a press in a panel window opened a dialog there, led to the transcript, or turned on a panel that is in the main window.

A blocked window draws its pane disabled with `Waiting for an answer in the main window` over it; a press on it raises the main window.

- [ ] **Step 1:** Tests, expected to FAIL:
  - `typing_in_a_panel_window_leaves_the_draft`: with the draft `abc`, text, Backspace, Enter, Tab, Ctrl+V and a paste in the `Log` window: draft, agent and message count are unchanged.
  - `a_permission_request_is_not_answered_from_a_panel_window`: `y`, `a`, `n`, Enter and Esc in the `Tasks` window leave `permission_queue` as it was, and the window is not dimmed.
  - `memory_keys_work_in_its_window`: Down moves the cursor; with a draft, Enter and Delete change nothing.
  - `a_shortcut_raises_the_window_every_time`: `Log` torn off and `Tasks` in front in the main window; `Alt+L` twice: `Focus` was sent to the `Log` window twice, `show_tasks_panel` is true and `show_log` false.
  - `a_refused_focus_asks_for_attention`: `set_focused(false)`, 0.4 s later exactly one `RequestUserAttention`; with `true`, none.
  - `alt_2_gives_the_workflow_window_the_keyboard`, from the main window: what is typed in the window afterwards lands in the workflow and not in the draft.
  - `alt_1_in_a_panel_window_goes_to_the_transcript`: `Focus` for `ROOT`, and the prompt has the focus there.
  - `a_dialog_dims_the_panel_windows`: the command palette, opened with its key in the `Log` window: the main window is raised, the window shows the note, and its buttons do nothing.
  - `the_session_list_does_not_take_keys_of_a_panel_window`.
- [ ] **Step 2:** Implement. **Step 3:** Run `-E 'test(test_panel_windows) + test(test_keys::) + test(test_workflow_tabs_gui::) + test(test_dialogs)'`. Expected: PASS. Commit `feat: keys and dialogs work with panel windows`.

### Task 5: The menu of a tab

**Files:** Modify `src/dock_tabs.rs`, `src/shell.rs`. Test: `tests/test_tab_tear_off.rs` (new, in `all.rs`).

**Interfaces - Produces:** `TabTitles::with_tear_off(self, asked: &'a RefCell<Option<TearOff>>) -> Self`; `dock_tabs::take_strip_right_click(ctx: &egui::Context) -> Option<egui::Pos2>`.

Movable tabs: `DockContent::panel_menu` adds `Move to own window` above craft-ui's entries. Left tabs: the guard still takes the right-click from craft-ui, and now remembers where it was released; the shell finds the tab by the ids under "Facts" and opens a Material menu (`menu_frame`, `menu_item`) there with this one entry. It closes on a choice, `Esc` or a press elsewhere. `Sessions` gets none.

- [ ] **Step 1:** Tests, expected to FAIL: `the_menu_moves_a_tab_out` (`Workflow`, `Diff`), `a_fixed_tab_has_a_menu_with_one_entry` (all five: exactly one menu item, and choosing it opens the window), `sessions_and_transcript_have_no_such_entry`, `escape_closes_the_menu_only` (a running turn goes on).
- [ ] **Step 2:** Implement. **Step 3:** Run `-E 'test(test_tab_tear_off::) + test(test_dock)'`. Expected: PASS. Commit `feat: move a tab to its own window from its menu`.

### Task 6: Dragging a tab out

**Files:** Modify `src/dock.rs`, `src/dock_tabs.rs`, `src/shell.rs`. Test: `tests/test_tab_tear_off.rs`.

**Interfaces - Produces:** `dock::drawn_permissions(pane: PaneId) -> Permissions`: `pane.permissions()`, but `movable: true` for the left tabs. Only the dock's drawing uses it.

`TabTitles::resolve_drag` decides, with `outside = !pointer.has_pointer() || !ctx.content_rect().contains(request.pointer)`:

| Drag | Answer |
| --- | --- |
| Tab that can be torn off, outside | `Some(default)`; on release it asks for `TearOff { pane, pointer: Some(..) }`; before that it draws the label, kept inside the window |
| Left tab, inside | `Some(default)`: nothing moves |
| Whole group that starts with `Sessions` or a left tab | `Some(default)`: the group stays fixed, as today |
| Everything else | `None`: as today |

- [ ] **Step 1:** Tests, expected to FAIL unless noted: `a_drop_outside_opens_a_window` (`Workflow`, `Log`; release at (-80, 40)), `leaving_the_window_opens_one` (`PointerGone` during the drag, as on X11 and Windows), `the_label_shows_only_outside`, `escape_cancels_the_drag`. Expected to PASS before and after, as guards: `a_drop_inside_moves_the_workflow_as_before`, `a_fixed_tab_stays_when_dropped_inside`, `the_left_group_cannot_be_dragged` (the layout is equal before and after), `a_click_still_selects_a_fixed_tab`.
- [ ] **Step 2:** Implement. **Step 3:** Run `-E 'test(test_tab_tear_off::) + test(test_dock) + test(test_panel_windows)'`. Expected: PASS. Commit `feat: drag a tab out of the window`.

### Task 7: Documents and the whole check

**Files:** Modify `SPEC.md` (section 6), `GUI-QUICKSTART.md` (a section on own windows; section 13a says today that the tab cannot be moved), `QUICKSTART.md`, `CHANGELOG.md`, `docs/NEWUI.md`, and the module comments of `dock.rs` and `dock_tabs.rs` that say fixed tabs have no menu.

- [ ] **Step 1:** Write them: how to tear off (drag, menu, palette), closing brings back, not reopened after a restart, X11 and Windows open on leaving, dialogs appear in the main window. Run `python3 scripts/check-doc-links.py`. Expected: `doc links ok`.
- [ ] **Step 2:** Run, output to files in `target/temp/`: `cargo fmt --check`; `cargo clippy --workspace --all-targets`; the CI dead-code lint, `RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports' CARGO_TARGET_DIR=$PWD/target/temp/deadlint cargo check --workspace --lib --all-features --locked -j 3`; the `scripts/check-*` guards; `timeout 1500 cargo nextest run -p codemason-gui -p codemason-app-core --no-fail-fast`. Expected: all clean. Commit `docs: tabs in windows of their own`.
- [ ] **Step 3:** By hand, by the user, on GNOME with Wayland. Part 2 is not built before this is done:
  1. Drag `Workflow` and `Log` out. Does letting go outside open the window?
  2. Minimize one window and cover another. Do the rest stay quick while a turn is running?
  3. Move a window to the other monitor, with another scale if there is one. Is the text sharp and does a click land where it should?
  4. Press `Alt+2` while the workflow window is covered. Does it come to the front or ask for attention?

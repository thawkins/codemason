# Workflow Live View Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Watch a workflow run as a graph in a dockable pane, open each step's session, and approve, reject, cancel or resume the run there.

**Architecture:** `codemason-workflow` computes step positions. `codemason-app-core` owns the pane's state: a background read builds a snapshot, which housekeeping adopts, and actions run in the background through `WorkflowService`. `codemason-gui` only draws that state and reports what was pressed.

**Tech Stack:** Rust 2024, egui 0.37 (`egui::Scene`, craft-ui docking), tokio, rusqlite, cargo nextest, egui_kittest.

**Spec:** `docs/superpowers/specs/2026-12-22-workflow-live-view-design.md` (approved 2026-12-22). Read it with this plan.

## Global Constraints

- No new dependency. `codemason-workflow` keeps only `serde`, `serde_json` and `thiserror`.
- The pane never writes a workflow file, never starts a run, and does not open when a run starts.
- Only a person approves: no agent tool, event or timer may reach the approve path.
- GUI from `codemason_gui::material` and `Palette::m3`; a missing component is added there with a test.
- State is shown by icon and text as well as colour.
- Storage is never read on the draw thread.
- Refresh: on `WorkflowRunUpdated`, and every 3 seconds while the pane is shown.
- Tests live in each crate's `tests/`, one `test_*.rs` per unit, added to that crate's `tests/all.rs`. No inline `#[cfg(test)]` modules.
- See each new test fail before the code makes it pass. Never weaken an existing assertion.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'`, not the full workspace, per task.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` clean before each commit.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, ASCII only.
- Tests write only under `target/temp/` or a temp dir; tests touching env or cwd take `crate::global_env_lock()`.
- Commit locally on `claude/workflow-live-view` only. Do not push.

## Review Focus

1. **A step output of many megabytes.** The details show the first 32 KB and say the rest is in the session. Test in Task 5.
2. **Two approvals wait at once.** Approve decides the selected step, never the other. Test in Task 6.
3. **The run was decided or ended elsewhere between drawing and clicking.** The refusal is shown in the pane; nothing is retried. Test in Task 6.
4. **The user switches to a session of another project while the pane is open.** The run stays shown and becomes view-only. Test in Task 6.
5. **A saved position is huge or two saved positions are equal.** The graph still fits, and every step stays reachable from the list. Test in Task 4.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-storage/src/storage/workflow_runs.rs` | Add the list query without stored text |
| `crates/codemason-agent/src/workflow/service.rs` | `run_heads`, `owns_folder`, bounded `status(None)` |
| `crates/codemason-agent/src/task/mod.rs` | Settle a foreground agent whose future is dropped or panics |
| `crates/codemason-workflow/src/layout.rs` (new) | Step positions |
| `crates/codemason-app-core/src/workflow_pane.rs` (new) | Pane types and building a view from a report |
| `crates/codemason-app-core/src/app/workflow_pane.rs` (new) | Reads, actions and polling on `App` |
| `crates/codemason-gui/src/material/step_card.rs` (new) | The step card |
| `crates/codemason-gui/src/panels/workflow.rs` (new) | The pane |
| `crates/codemason-gui/src/panels/workflow/graph.rs` (new) | The `Scene`, cards and links |

---

### Task 1: Bounded run queries

**Files:** Modify `workflow_runs.rs`, its re-export in `storage.rs`, `service.rs`, `workflow/mod.rs`. Test: `codemason-storage/tests/test_workflow_runs.rs`, `codemason-agent/tests/test_workflow_runner.rs`.

**Interfaces - Produces:**

```rust
// codemason-storage
pub struct WorkflowRunHead {
    pub id: String, pub name: String, pub working_dir: String,
    pub status: WorkflowRunStatus, pub owner: Option<String>,
    pub heartbeat_ms: i64, pub started_ms: i64,
    /// Whether an approval still waits for a decision.
    pub has_waiting_step: bool,
}
pub fn workflow_run_heads(&self, folder: Option<&str>, limit: usize) -> Result<Vec<WorkflowRunHead>>;
// codemason-agent
pub struct RunHead { pub id: String, pub name: String, pub working_dir: String,
    pub status: DisplayStatus, pub started_ms: i64 }
impl WorkflowService {
    pub async fn run_heads(&self, limit: usize) -> Result<Vec<RunHead>, WorkflowError>;
    pub fn owns_folder(&self, folder: &str) -> bool; // the canonical comparison in ensure_own_folder
}
```

- [ ] **Step 1: Write the failing tests**
  - Storage `run_heads_filter_by_folder_and_count`: runs `a1`, `b1`, `a2` in folders `a`, `b`, `a`; `heads(Some("a"), 1)` is `[a2]`; `heads(None, 2)` is `[a2, b1]`; `has_waiting_step` is true only for a run with a waiting step.
  - Agent `latest_status_reads_only_its_own_folder`: a newer run of another folder has its status set to `bogus` through a second connection; `status(None)` still returns this folder's run. Today it fails on the unreadable row.
  - Agent `run_heads_show_the_same_status_as_reports`: for a live, a stale, a waiting, a decided-but-parked and a completed run, each head's status equals `status(Some(id)).status`.
- [ ] **Step 2: Run both files.** Expected: compile errors for the new names; with the names stubbed, `latest_status_reads_only_its_own_folder` fails.
- [ ] **Step 3: Implement.** The query selects the listed columns only and uses `EXISTS` for `has_waiting_step`. Move the status rule of `read_report` into one function used by both heads and reports. `status(None)` uses `workflow_run_heads(Some(folder), 1)`, then `workflow_run(id)`. `ensure_own_folder` uses `owns_folder`.
- [ ] **Step 4: Run both files.** Expected: PASS.
- [ ] **Step 5: Commit** `fix: read only the wanted run for a workflow status`

### Task 2: Foreground agents always settle

Cause, from the code: `spawn_sync_with_allowed_tools` updates its task entry after awaiting the run. If the future is dropped or panics, that code never runs and the entry stays `Running`.

**Files:** Modify `crates/codemason-agent/src/task/mod.rs` and the "Do not drop the future" note on `run_agent` in `workflow/steps.rs`. Test: `crates/codemason-agent/tests/test_workflow_steps.rs`.

- [ ] **Step 1: Write the failing tests**
  - `dropped_agent_is_cancelled`: start `run_agent` with a reply that never ends, wait for its session, abort the task. Eventually `tasks_snapshot()` holds no `Running` entry for that session, its cancel flag was set, and one `SubagentCancelled` was published.
  - `panicked_agent_is_failed`: a provider that panics. The entry is not `Running`, and one `SubagentComplete` with `success: false` and status `failed` was published.
- [ ] **Step 2: Run** `-E 'test(test_workflow_steps::)'`. Expected: both new tests FAIL because the entry is still `Running`.
- [ ] **Step 3: Implement** a private drop guard created right after the entry is registered and disarmed when the normal path settles it. On drop it sets the cancel flag, marks the entry `Cancelled` (or `Failed` when `std::thread::panicking()`), sets `completed_at` and `reported`, arms `has_pending_background`, removes the cancel flag, suspend flag and inbox, and publishes the event. It must not hold a map guard while publishing.
- [ ] **Step 4: Run** the file and `-E 'test(test_tool_task_adapters::)'`. Expected: PASS.
- [ ] **Step 5: Commit** `fix: settle a sub-agent whose caller stopped or panicked`

### Task 3: The unexplained `uncertain` check

`parse_verdict` accepts only the JSON object, optionally in one code fence, and the unusable reply is not kept: `run_role_check` replaces the output with the reason. Whether that is the cause is not known.

**Files:** `crates/codemason-agent/src/workflow/steps.rs`. Test: `test_workflow_steps.rs`.

- [ ] **Step 1: Reproduce.** In a scratch project under `target/temp/`, run a workflow with one agent step and one role check using the configured model, 5 times. This uses model tokens. For each run, record the check's exit, its reason, and the last assistant message of its session.
- [ ] **Step 2: Decide from the evidence.**
  - Every reply is a valid verdict: change nothing, and record that it did not reproduce.
  - A reply holds a valid verdict in a form `parse_verdict` rejects: show the user the replies and the proposed rule before changing the parser. It is strict on purpose: an unclear reply must never read as a pass.
  - Anything else: stop and report the finding.
- [ ] **Step 3: If a change was agreed,** add the recorded reply as a failing case in `verdict_parsing`, plus a case where the prose contradicts the object and the result stays `None`. Implement, run the file, expect PASS.
- [ ] **Step 4: Update** section 6.1 of `docs/plans/VISUALWORKFLOW.md` with the finding, and commit.

### Task 4: Automatic layout

**Files:** Create `crates/codemason-workflow/src/layout.rs`; export from `lib.rs`. Test: `crates/codemason-workflow/tests/test_layout.rs`.

**Interfaces - Produces:**

```rust
pub const COLUMN: f64 = 240.0;
pub const ROW: f64 = 120.0;
/// Position of every step, by step id.
pub fn layout(workflow: &Workflow) -> BTreeMap<String, [f64; 2]>;
```

Rules: a step's column is the longest path of links from a start step. Rows within a column follow `step_order`. A saved position is used as is, unless a coordinate is not finite or beyond +/-1,000,000, which counts as unsaved. An unsaved step moves down by `ROW` until it is at least `COLUMN` across or `ROW` down from every placed step. Links to unknown steps are ignored.

- [ ] **Step 1: Write the failing tests**
  - `chain_uses_one_row`: build, test, review, accept give `[0,0] [240,0] [480,0] [720,0]`.
  - `branch_and_join`: `a` to `b` and `c`, both to `d`: `b` `[240,0]`, `c` `[240,120]`, `d` `[480,0]`.
  - `join_follows_the_longest_path`: `a->b->c` and `a->c`: `c` is in column 2.
  - `repeat_does_not_move_steps`: adding `repeat` to a check changes no position.
  - `disconnected_step_is_placed_apart`: no two steps share a position.
  - `saved_positions_win`: a saved `[37.5,-10]` is returned exactly, and an unsaved step does not overlap it.
  - `unusable_saved_positions_are_replaced`: `1e300` is arranged instead; two equal saved positions are both kept.
  - `cycle_terminates`: a cyclic file still places every step.
- [ ] **Step 2: Run** `-p codemason-workflow -E 'test(test_layout::)'`. Expected: FAIL, no `layout`.
- [ ] **Step 3: Implement** `layout`, going through `step_order` once. Links that point backwards in that order do not affect columns.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat: arrange workflow steps for drawing`

### Task 5: Pane state and refresh

**Files:** Create `crates/codemason-app-core/src/workflow_pane.rs` and `src/app/workflow_pane.rs`. Modify `app/state.rs`, `app/init.rs`, `app/housekeeping.rs`, `app/pending.rs`, and `on_workflow_run_updated` in `app/slash/workflow.rs`. Test: `crates/codemason-app-core/tests/test_workflow_pane.rs`.

**Interfaces**
- Consumes: Task 1 `run_heads`, `owns_folder`; Task 4 `layout`.
- Produces:

```rust
pub enum StepState { NotStarted, Running, Waiting, Interrupted, Cancelled, Finished(Exit) }
impl StepState { pub const fn as_str(self) -> &'static str } // "not started", "running", ..., the exit's name
pub struct StepView {
    pub id: String,
    /// `None` when the stored file cannot be parsed.
    pub kind: Option<&'static str>,
    pub state: StepState,
    pub attempts: Vec<WorkflowStepRow>, // oldest first
}
pub struct GraphLink { pub from: String, pub to: String, pub label: String, pub repeat: bool }
pub struct Graph { pub positions: BTreeMap<String, [f64; 2]>, pub links: Vec<GraphLink> }
pub struct RunView {
    pub report: RunReport, pub own_folder: bool,
    pub steps: Vec<StepView>,           // in run order
    pub graph: Result<Graph, String>,   // Err: why the file cannot be drawn
}
impl RunView { pub fn new(report: RunReport, own_folder: bool) -> Self }
/// At most 32 KB (32768 bytes), cut at a character, and whether it was cut.
pub fn shown_text(text: &str) -> (&str, bool);

#[derive(Default)]
pub struct WorkflowPane {
    pub shown: bool,
    pub runs: Vec<RunHead>,             // 20 newest, every folder
    pub selected_run: Option<String>,
    pub run: Option<RunView>,
    pub selected_step: Option<String>,
    pub note: String,
    pub error: Option<String>,          // the last failed read or action
    // private: read slot, last read time, "read again" flag
}
// App: pub workflow_pane: WorkflowPane
impl App {
    pub fn open_workflow_pane(&mut self, run: Option<String>);
    pub fn select_workflow_run(&mut self, id: String); // clears view, step and note
    pub fn refresh_workflow_pane(&mut self);           // adopt a finished read, start a due one
}
```

A repeat link goes from the check to `repeat.from`, labelled `contradicted, max N`. A stored `Running` step of an interrupted run is `Interrupted`. With no selected run, the first read picks the newest run of the focused session's folder. `selected_step` is kept if it still exists; otherwise the first waiting step is chosen, then the first running, then the first step.

- [ ] **Step 1: Write the failing tests**
  - `view_shows_every_step_in_order`: an unstarted step is `NotStarted`; a step with two attempts takes the state of the latest and keeps both.
  - `interrupted_run_has_no_running_step`.
  - `links_carry_exits_and_the_repeat_limit`.
  - `unreadable_file_keeps_the_step_list`: a broken `source` gives `graph` `Err` and lists the steps from the stored attempts.
  - `long_output_is_cut`: 1 MB of a two-byte character gives at most 32768 bytes and `true`.
  - `event_refreshes_the_pane`: a real run to its approval, pumped as in `test_workflow_command.rs`; the view's approval is `Waiting` and selected.
  - `other_process_changes_are_seen_without_events`: change the run directly in storage, publish nothing; after 3 seconds a refresh shows it.
  - `late_answer_is_dropped`: a read started for run A lands after run B was selected; B stays shown.
  - `failed_read_keeps_the_last_view`: `error` is set and `run` is unchanged.
  - `hidden_pane_reads_nothing`, and `has_pending_work` is false while it is hidden.
- [ ] **Step 2: Run** `-p codemason-app-core -E 'test(test_workflow_pane::)'`. Expected: FAIL.
- [ ] **Step 3: Implement.** Follow `refresh_autofix_panel` for the slot, but spawn on the tokio runtime because the service is async. The result carries the run id it was asked for. Events set the "read again" flag, so a change during a read is not lost. Call the refresh from housekeeping. `has_pending_work` covers a read in progress, and `next_periodic_due` includes the pane's next read even when the sidebar is hidden.
- [ ] **Step 4: Run** the file, `test(test_workflow_command::)` and `test(housekeeping)`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: keep the state of a workflow run for a live view`

### Task 6: Actions and ways to open the pane

**Files:** Modify `app/workflow_pane.rs`, `app/slash/workflow.rs`, `app/slash.rs` (subcommand list), `app/state.rs` (command description), `shortcuts.rs`, `app/session_ops.rs` (`run_action`). Test: `test_workflow_pane.rs`, `test_workflow_command.rs`.

**Interfaces - Produces:**

```rust
pub enum WorkflowPaneAction {
    Approve { step: String, note: String }, Reject { step: String, note: String },
    Cancel, Resume,
}
impl RunView { pub fn allows(&self, action: &WorkflowPaneAction) -> bool }
impl App {
    pub fn request_workflow_action(&mut self, action: WorkflowPaneAction); // on the selected run
    pub fn workflow_action_running(&self) -> bool;
    pub(crate) async fn poll_workflow_action(&mut self);
    pub fn open_workflow_step_session(&mut self, session_id: &str); // failure goes to `error`
}
```

`allows` is false for a run of another folder. Approve and Reject need that step waiting, Cancel needs an unfinished run, Resume needs an interrupted one. The palette action is `keyless("workflow.view", "Show Workflow Run", None)`. A new shortcut key is not part of the design.

- [ ] **Step 1: Write the failing tests**
  - `approve_decides_the_selected_step`: two approvals wait; approving the second with a note stores that note and leaves the first waiting.
  - `approved_run_continues_here_and_is_followed`: the run completes and `workflow_runs` linked it to the focused session.
  - `refused_action_is_shown`: the run is cancelled in storage first; Approve sets `error` to the service's message and changes nothing.
  - `run_of_another_folder_is_view_only`: after focusing a session elsewhere, `own_folder` is false, `allows` is false for all four actions, and a request does not reach the service.
  - `one_action_at_a_time`: a second request while one runs is ignored.
  - `cancel_and_resume_from_the_pane`.
  - `view_command_opens_the_pane`: `/workflow view` shows the newest run of this folder; `/workflow view <prefix>` that one; an unknown id leaves the pane closed and replies with the usual error.
  - `starting_a_run_does_not_open_the_pane`.
- [ ] **Step 2: Run** both files. Expected: the new tests FAIL.
- [ ] **Step 3: Implement.** The spawned action returns its text and any `RunHandle`. `poll_workflow_action`, called from housekeeping, passes the handle to `follow_workflow_run` and requests a read. Use `PromptMode::Ask`. Clear `note` only after a decision succeeded. Add `view [run]` to `HELP`, the subcommand list and the command description.
- [ ] **Step 4: Run** both files and `test(shortcuts)`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: act on a workflow run from its live view`

### Task 7: Step card

**Files:** Create `crates/codemason-gui/src/material/step_card.rs`; modify `material/mod.rs`, `icons.rs`. Test: `crates/codemason-gui/tests/test_material_step_card.rs`.

**Interfaces - Produces:**

```rust
pub const SIZE: egui::Vec2 = egui::vec2(176.0, 72.0);
pub enum StepTone { Idle, Active, Attention, Good, Bad, Muted }
pub struct StepCard<'a> { pub title: &'a str, pub kind: &'a str, pub state: &'a str,
    pub icon: Icon, pub tone: StepTone, pub selected: bool }
pub fn step_card(ui: &mut egui::Ui, palette: &Palette, rect: egui::Rect, card: &StepCard<'_>) -> egui::Response;
```

- [ ] **Step 1: Write the failing tests:** `card_is_a_named_button` (accessible name `review, check, waiting`, role Button, selected state exposed); `tones_differ_in_every_theme` (every theme gives readable contrast, as in the existing badge test); `long_title_is_cut_inside_the_card`; `click_and_enter_both_press_it`.
- [ ] **Step 2: Run** `-p codemason-gui -E 'test(test_material_step_card::)'`. Expected: FAIL.
- [ ] **Step 3: Implement** on `paint_card_filled`, `paint_state_layer` and `paint_focus_ring`, with colours from `Palette::m3`. Add an `Icon` only where no existing one fits.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat: add a Material step card`

### Task 8: The pane

**Files:** Create `panels/workflow.rs` and `panels/workflow/graph.rs`. Modify `panels.rs`, `dock.rs`, `shell.rs`. Test: `crates/codemason-gui/tests/test_workflow_panel_gui.rs`, `tests/test_dock.rs`.

**Interfaces**
- Consumes: Tasks 5 to 7.
- Produces: `PaneId::Workflow` (label `Workflow`, default permissions, shown while `app.workflow_pane.shown`, closed by clearing that flag, after `Diff` in the default right column); `pub fn workflow_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette)`; public label constants `FIT`, `APPROVE`, `REJECT`, `CANCEL_RUN`, `RESUME`, `OPEN_SESSION`, `STEPS_LABEL`, `NO_RUNS`.

- [ ] **Step 1: Write the failing tests**
  - `step_list_is_usable_by_keyboard`: with keys only, reach the list, move Down to a step, and see its details and the graph selection follow; then reach and press Approve.
  - `clicking_a_card_selects_the_step`.
  - `note_typing_stays_in_the_note`: typing a note leaves the prompt's draft unchanged.
  - `cancel_asks_first`: Cancel opens a confirmation; Esc changes nothing; confirming cancels.
  - `view_only_run_names_its_folder`: no action buttons, and the folder is shown.
  - `open_session_focuses_the_step_session`.
  - `narrow_pane_keeps_actions_reachable`: at 280 points wide every action is inside the pane.
  - `output_is_plain_text`: output with Markdown and a link is shown literally.
  - `empty_and_error_states`: `NO_RUNS` without runs; an unparsable file shows its reason and the step list.
  - In `test_dock.rs`: `workflow_pane_opens_beside_diff`, `workflow_pane_reopens_where_it_was`, and `older_layout_without_the_workflow_pane_loads`.
- [ ] **Step 2: Run** both files. Expected: the new tests FAIL.
- [ ] **Step 3: Implement the dock parts.** Three existing assertions in `test_dock.rs` list the right column as `[Queue, Diff]`. Extend them to the new default, and keep the saved-layout fixture in its old form to prove that old files still load.
- [ ] **Step 4: Implement the pane** in the spec's order: run picker (`material::select`) and actions, graph, step list, details. Register keyboard controls with `panels::keyboard_owner`, and confirm Cancel with `dialogs::command_confirm`. Details show output, reason, earlier attempts, the approval's message and a note field.
- [ ] **Step 5: Implement the graph** with `egui::Scene`, zoom range 0.1 to 1.5. Fit when a run is first shown and on Fit, never on a refresh. Draw links behind the cards from right edge to left edge with an arrow and the label at the middle; draw repeat links below the cards, dashed. Label text must not overlap a card.
- [ ] **Step 6: Run** both files. Expected: PASS.
- [ ] **Step 7: Commit** `feat: show workflow runs in a live pane`

### Task 9: Check it for real and document it

**Files:** `SPEC.md` (section 19H and the `/workflow` row), `QUICKSTART.md` (Workflows), `CHANGELOG.md`, `docs/plans/VISUALWORKFLOW.md` (phase 2 status).

- [ ] **Step 1: Watch a real run** in the application, in a scratch project under `target/temp/`: a branch, a join, a repeat and an approval. Confirm the running, waiting and failed states, open a step's session, and approve from the pane. Then watch one started by `cdmn workflow run` in a shell. Look at a light and a dark theme, and at a narrow and a floating pane.
- [ ] **Step 2: Fix what that finds,** each with a failing test first.
- [ ] **Step 3: Update the documents.** Say that runs of other folders are view-only and that starting a run does not open the pane.
- [ ] **Step 4: Run the final checks** once, with output saved under `target/temp/`: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `timeout 1500 cargo nextest run --no-fail-fast -p codemason-workflow -p codemason-storage -p codemason-agent -p codemason-app-core -p codemason-gui`, and `scripts/check-security-unwraps.sh`, `scripts/check-silent-errors.sh`, `scripts/check-test-env-isolation.sh`. Expected: all pass.
- [ ] **Step 5: Commit** `docs: describe the workflow live view`

# Workflow Dry Run Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person steps through the open workflow in the editor, chooses the result of each step, and sees where a real run would go, without anything being started.

**Architecture:** `DryRun` in the pure crate `codemason-workflow` holds the choices and works out what would run, with `RunState` (the rules of the real runner) and the runner's start rules. The open `Document` holds a dry run and what is selected in it, so closing or replacing the document ends it. The `Edit` side of the Workflow tab draws the dry run in place of the editor while there is one.

**Tech Stack:** Rust 2024, the egui/eframe 0.37 fork, egui_kittest, cargo nextest. No new dependency.

**Spec:** [`docs/superpowers/specs/2026-12-28-workflow-dry-run-design.md`](../specs/2026-12-28-workflow-dry-run-design.md)

It is one pull request. Tasks 1 to 3 change nothing that a person sees.

## Decisions that the spec leaves open

The user approves these with the plan.

| Case | Decision |
| --- | --- |
| Walking by keyboard | After a result is chosen with a key, the first result of the next step has the focus, so Enter walks the good path. At the end the path list has it |
| A key that is held, or the second press of a double-click | Chooses nothing |
| Selecting an earlier choice in the path | Shows that step as it was then: its prompt, its attempt and the result chosen. It has no buttons; `Back` changes it |
| Selecting a step that has not run | Shows what it would do, without buttons |
| A name that is being typed when `Dry run` is pressed | Is used first, as with `Save`. If it is refused, no dry run starts and the reason is shown |
| `Load from disk`, chosen in a question that comes up during a dry run | Ends the dry run, because the workflow is another one |

## Global Constraints

- Nothing is started, written or sent. `DryRun` stays in `codemason-workflow`, which has no I/O and no async. No tool, event, timer or scheduled job opens a dry run or chooses in it.
- The runner (`crates/codemason-agent/src/workflow/runner.rs`) and the file format are not changed.
- Texts, exactly: `Dry run`, `DRY RUN - nothing is started`, `Back`, `Restart`, `Fit`, `Close dry run`, `Path so far`, `Agent starts`, `Inputs`, `Result`, `attempt 2 of 3`, `queued`, `The run would complete`, `The run would fail`, `(input goal)`, `(output of build)`.
- While a dry run is open the workflow cannot be edited, saved or run from the pane, by button or key. A question of the editor comes first, and its `Save` still saves.
- Input values are kept while the workflow is open and are not passed to a real run.
- Whether a command would be allowed, the `minutes` limit and cost are not shown. No slash command. No drafting by an agent.
- Text from the file is drawn literally, with hidden characters written out (`crate::written_out`).
- `cargo fmt` after every `.rs` edit; clippy without warnings; `///` docs; ASCII only; no new `unsafe`; no production `.unwrap()` or `.expect()`; no new crate in the lockfile.
- Tests go in `tests/test_*.rs`, with a `mod` line in `tests/all.rs`. They write only under `target/temp/` or a temporary directory. No existing assertion is changed. Every new test is seen to fail without its change.
- Material components (`codemason_gui::material`) before plain egui widgets.

## Facts the tasks rely on

Read in the code at `c964dbc2`.

- `RunState::{new, apply, active, outcome, output_view}` is pure. `active()` is in `Workflow::step_order` and is empty once the run has an outcome. A check that repeats resets its loop body inside `apply`.
- The runner's `start_steps` goes through `active()` in order. It skips what runs or waits. An approval waits and does not count for `parallel`. An agent step, or a check by an agent, that finds `agent_starts` used up sets the agent limit and ends the pass. Otherwise a step starts if fewer than `max(parallel, 1)` run, and the pass goes on, so that later approvals are still asked. After the limit nothing starts; once nothing runs the run fails, also when approvals wait.
- A check with `run` is a command, also when it has a role. A step is a check by an agent only without `run`.
- `Document::can_run` is: no unfinished field, no error, nothing unsaved. `App::change_workflow` is the one way to change or select in the document, and does nothing while `workflow_editor_blocked`.
- `Document::replace_text` is what `Load from disk` calls. Opening another file replaces the whole `Document`.
- In the pane, `take_pane_keys` takes the editor's keys before anything is drawn; `home` says what gets the focus when no control has it; `StepList` and `Canvas` are shared with the `Run` side. `Canvas::exits: None` is a view-only canvas.
- A workflow window draws the same pane, and what the pane keeps in egui memory is under `workflow_slot`.

## Review Focus

1. **A path that differs from a real run** at the limits: an approval next to a full `parallel`, the agent limit while something still runs, a check by command that also has a role. The dry run must end the same way. Tested in Tasks 1 and 2.
2. **A loop:** the path has the same step several times. Selecting the first `build` shows the first prompt, and the arrow keys pass both rows. Tested in Tasks 3 and 5.
3. **A question comes up during a dry run** (quit with unsaved changes): `Save` saves, `Cancel` returns to the dry run as it was, `Load from disk` ends it. Tested in Task 3.
4. **Keys of the editor pressed during a dry run:** `Ctrl+Z`, `Ctrl+S`, `Delete` and `Alt` with an arrow change nothing and do not reach the prompt. Tested in Task 5.
5. **A long prompt or a narrow pane:** the results stay reachable without scrolling through the whole prompt. Tested in Task 4.

---

### Task 1: `DryRun`, the rules

**Files:**
- Create: `crates/codemason-workflow/src/dry_run.rs`
- Modify: `crates/codemason-workflow/src/lib.rs` (module, re-exports, crate docs), `crates/codemason-workflow/src/state.rs` (one `pub(crate)` reader of the attempts used)
- Test: `crates/codemason-workflow/tests/test_dry_run.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `RunState`, `Workflow`, `render`, `references`, `skipped_output`.
- Produces:

```rust
pub struct Choice { pub step: String, pub exit: Exit }

pub enum DryStep { Running, Waiting, Queued, Finished(Exit), Skipped, NotReached }

pub enum DryEnd {
    Completed,
    /// `running` would still finish in a real run.
    Failed { step: String, exit: Exit, running: Vec<String> },
    /// `step` is the agent step for which no start was left.
    AgentLimit { step: String },
}

impl DryRun {
    pub fn new(workflow: Arc<Workflow>) -> Self;
    /// `StateError::NotActive` for a step that is not running or waiting, also when queued.
    pub fn choose(&mut self, step: &str, exit: Exit) -> Result<(), StateError>;
    pub fn choices(&self) -> &[Choice];
    /// This dry run as it was after the first `choices` choices.
    pub fn after(&self, choices: usize) -> Self;
    /// Steps whose result can be chosen, in step order. Empty at the end.
    pub fn open_steps(&self) -> Vec<&str>;
    pub fn step(&self, id: &str) -> DryStep;
    /// For a check that repeats: (present attempt, most attempts).
    pub fn attempt(&self, check: &str) -> Option<(u32, u32)>;
    pub fn agent_starts(&self) -> u32;
    pub fn end(&self) -> Option<DryEnd>;
    /// The prompt or message of `step`, filled in; the command as it is; `None` for an unknown step.
    pub fn text(&self, step: &str, inputs: &BTreeMap<String, String>) -> Result<Option<String>, TemplateError>;
}
```

`after` makes a new `DryRun` and applies the choices again, so nothing is ever undone. `Back` is `after(choices().len() - 1)`.

`text`: an input takes its value in `inputs`, else its default, else `(input <name>)` when it is required and nothing when it is optional; a required one with an empty value also reads `(input <name>)`. A step output goes through `render` as in a real run, with `(output of <id>)` as the output for `OutputView::Latest`. For a step that has not started, each output it reads is `(output of <id>)`.

- [ ] **Step 1: Write the failing tests**, each on a small workflow in JSON:
  - `straight_path_completes`: `build` done, `accept` approved gives `Completed`; `open_steps` is `["build"]`, then `["accept"]`, then empty.
  - `an_unlinked_bad_exit_fails`: `Failed { step: "test", exit: Failed, running: [] }`; steps after it are `NotReached`.
  - `the_other_branch_is_skipped`: a check linked on `confirmed` and `uncertain` to two steps; after `confirmed` the other is `Skipped`.
  - `a_join_waits_for_both`: the joined step is `NotReached` after one, `Running` after both.
  - `contradicted_repeats_until_the_attempts_are_used`: `max_attempts` 3; `attempt("review")` is `(1, 3)`, `(2, 3)`, `(3, 3)`; the third `contradicted` ends with `Failed`.
  - `parallel_queues_steps`: `parallel` 2 with commands `a`, `b`, `c` and the approval `d`: `c` is `Queued`, `d` is `Waiting`, choosing for `c` is `NotActive`; after `a` is done `c` is `Running`.
  - `agent_limit_ends_the_run_once_nothing_runs`: the workflow of `agent limit reached` in `test_workflow_runner.rs` (`agent_starts` 1): after `first` is done, `end()` is `None` and `open_steps` is `["work"]`; after `work` is done, `AgentLimit { step: "second" }`, and `mark` never ran.
  - `agent_limit_ends_the_run_while_an_approval_waits`.
  - `a_check_with_a_command_starts_no_agent`: it has a role too; `agent_starts()` stays 0.
  - `failure_names_what_still_runs`: `running` is `["other"]`.
  - `after_restores_an_earlier_moment`: for every prefix of a path with a repeat, `after(n)` equals what a new `DryRun` with those choices gives for `step`, `attempt`, `agent_starts`, `end` and `text`; also from the end.
  - `text_reads_as_in_a_run`: given input, default, `(input goal)`, empty optional, `(output of build)` inside the data tag of `render`, a skipped step, and the empty output of the check on the first attempt.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-workflow -E 'test(test_dry_run::)'`. Expected: does not compile, `DryRun` not found.
- [ ] **Step 3: Implement `dry_run.rs`** by the start rules under "Facts".
- [ ] **Step 4: Run** `cargo nextest run -p codemason-workflow`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(workflow): work out the path of a dry run`

### Task 2: The dry run agrees with the real runner

**Files:**
- Test: `crates/codemason-agent/tests/test_workflow_dry_run.rs`, `tests/all.rs`. Move the shared helpers (`World`, `world`, `flow`, `agent`, `command`, `approval`, `link`, `updates`, `HOLD`, `block_on`) out of `test_workflow_runner.rs` into `tests/support/workflow_world.rs`, unchanged, and use them from both.

**Interfaces:**
- Consumes: `DryRun` of Task 1.
- Produces: nothing for later tasks.

`async fn agrees(w: &World, workflow: &Value, ...)` runs the workflow for real, takes the order in which steps started from the `running` and `waiting` events, and the stored exits in finish order. It then gives those exits to a `DryRun` and compares: the same steps started in the same order, the same number of agent starts, and the same end (`RunEnd::Completed` or `RunEnd::Failed` with the step or `agent limit reached`). Record for the dry run what is newly in `open_steps` after each choice.

- [ ] **Step 1: Write the tests:** `straight_path`, `both_sides_of_a_branch`, `join`, `parallel_limit`, `repeat_that_ends_well`, `repeat_that_runs_out`, `rejected_approval`, `agent_limit`. Where steps run at once, hold them with `HOLD` files of their own so that they finish in a fixed order.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-agent -E 'test(test_workflow_dry_run::) + test(test_workflow_runner::)'`. Expected: all pass. A difference is a bug in Task 1, not in the runner.
- [ ] **Step 3: Show that the tests prove something:** in `dry_run.rs` let approvals count for `parallel`, and then let the agent limit end the run at once. Each must make a test fail. Restore both.
- [ ] **Step 4: Repeat** the new tests 10 times. Expected: no failure.
- [ ] **Step 5: Commit** `test(workflow): a dry run takes the path of a real run`

### Task 3: The dry run of the open document

**Files:**
- Create: `crates/codemason-app-core/src/workflow_dry_run.rs`
- Modify: `crates/codemason-app-core/src/lib.rs`, `src/workflow_editor.rs` (`Document`), `src/app/workflow_editor.rs` (`App`)
- Test: `crates/codemason-app-core/tests/test_workflow_dry_run.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `DryRun`, `DryStep`, `DryEnd`, `Choice`.
- Produces:

```rust
// workflow_dry_run.rs
pub enum Shown {
    /// The choice at this index of the path.
    Choice(usize),
    /// A step as it is now.
    Step(String),
}

pub struct DryRunView { /* private */ }

impl DryRunView {
    pub fn run(&self) -> &DryRun;
    pub fn workflow(&self) -> &Workflow;
    /// `None` at the end, until something is selected.
    pub fn shown(&self) -> Option<&Shown>;
    pub fn shown_step(&self) -> Option<&str>;
    pub fn select(&mut self, shown: Shown);
    /// Select what a press on the card of `step` means: the step if it is open or has
    /// not run, else its last choice.
    pub fn select_step(&mut self, step: &str);
    /// Choose for the selected step, and select the first open step.
    pub fn choose(&mut self, exit: Exit) -> bool;
    pub fn back(&mut self) -> bool;
    pub fn restart(&mut self);
    /// The path: every choice, then every open step.
    pub fn path(&self) -> Vec<Shown>;
}

// Document
pub fn can_dry_run(&self) -> Result<(), String>;   // can_run without the check for unsaved changes; can_run calls it
pub fn dry_run(&self) -> Option<&DryRunView>;
/// Typed values over the defaults, for the inputs that the workflow has now.
pub fn dry_run_inputs(&self) -> BTreeMap<String, String>;

// App
pub fn start_workflow_dry_run(&mut self);
pub fn close_workflow_dry_run(&mut self);
pub fn change_workflow_dry_run(&mut self, change: impl FnOnce(&mut DryRunView));
pub fn set_dry_run_input(&mut self, name: &str, value: String);
```

After `back` the step whose choice was taken back is selected. `start_workflow_dry_run` first uses the name being typed, through `change_workflow`; a reason that it cannot start goes to `WorkflowEditor::error`. The four `App` methods do nothing while `workflow_editor_blocked`. `change_workflow` returns `false` while a dry run is open. `Document::replace_text` ends it. The document's selection and undo steps are not touched.

- [ ] **Step 1: Write the failing tests:**
  - `starts_with_unsaved_changes`: `can_run` is refused, `can_dry_run` is `Ok`; the dry run has the unsaved step.
  - `refused_with_an_error_or_an_unfinished_field`: the reasons are those of `can_run`.
  - `a_typed_name_is_used_first`, and a refused name starts nothing.
  - `nothing_can_be_edited_meanwhile`: `change_workflow` with an edit, undo and a selection returns `false`, and text and selection stay. After closing, `undo` works as before.
  - `choosing_selects_the_next_open_step`, also with two open steps and at the end.
  - `the_path_holds_a_step_once_per_attempt`: rows `build`, `review`, `build`; the first `build` is `Choice(0)`.
  - `back_goes_to_the_step_that_was_chosen_for`.
  - `inputs_outlive_an_edit`: typed `goal` is there in a second dry run; after the input is removed it is not in `dry_run_inputs`; `Question::Start` still has the default.
  - `questions_come_first`: with unsaved changes and a dry run, quitting asks; `Cancel` returns to the same path; `Save` writes the file; a changed file and `LoadFromDisk` end the dry run.
  - `leaving_ends_it`: closing the file and opening another one; no question about the dry run.
  - `nothing_is_written`: after a walk to the end, the file has the same bytes, `workflow_runs` is empty, and there is no new session.
  - `each_workflow_has_its_own`: one in the main tab, one parked in a window (`enter_workflow`).
- [ ] **Step 2: Run** `cargo nextest run -p codemason-app-core -E 'test(test_workflow_dry_run::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-app-core -E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): an open workflow can have a dry run`

### Task 4: The pane, by mouse

**Files:**
- Create: `crates/codemason-gui/src/panels/workflow_editor/dry_run.rs`
- Modify: `crates/codemason-gui/src/panels/workflow_editor.rs` (button, commands, `pane_body`, `forget`), `src/dialogs/workflow_editor.rs` (take the description of a step out of `Dialog::step`, for both)
- Test: `crates/codemason-gui/tests/test_workflow_dry_run_gui.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: everything of Task 3; `Canvas`, `StepList`, `StepCard`, `written_out`, `pane_button`.
- Produces: `pub const DRY_RUN`, and in `dry_run.rs` `pub const` for each text under "Global Constraints" and `PATH_LABEL = "Path so far"`; `pub(super) fn dry_run_ui(ui, app: &App, document: &Document, view: &DryRunView, palette, commands: &mut Vec<Command>)`; `Command::{StartDryRun, CloseDryRun, Choose(Exit), Back, Restart, ShowInPath(Shown), ShowStep(String), TypeInput(String, String)}`; `pub(crate) fn what_it_does<'a>(workflow: &Workflow, step: &'a Step) -> (Icon, String, Option<&'a str>)`.

`Dry run` is a text button before `Run`. When it is not available, the line below the buttons says so with the reason, as for `Save` and `Run`.

The panel of the selected step, from top to bottom: name and what it does; `attempt 2 of 3` for a check that repeats; the results as buttons; the command, prompt or message in a box; `Inputs`. The results are above the prompt, so that a long one never hides them. At the end, `The run would complete` or `The run would fail` with the reason is at the top of the panel, whatever is selected. A check by an agent also says `The agent is also told how to give its verdict.`

Cards: open is `StepTone::Active` with `now`, an open approval `Attention` with `waiting`, queued `Idle` with `queued`, finished `Good` or `Bad` with the exit, skipped `Muted` with `skipped`, not reached `Idle` with `not reached`. The graph has a canvas slot of its own (`dry run`), so the view of the editor stays.

Regions are side by side from `WIDE` on and stacked below that, in the order: path, panel, graph.

- [ ] **Step 1: Write the failing tests** (with `Rig` from `test_workflow_editor_gui.rs`):
  - `dry_run_button_needs_no_save_but_no_errors`.
  - `walks_to_the_end_by_mouse`: press `Dry run`, `done`, `approved`; the texts `DRY RUN - nothing is started` and `The run would complete` are there; `Save`, `Run`, `Undo edit` and the add buttons are not.
  - `cards_say_how_each_step_stands`, for each state above.
  - `prompt_shows_inputs_and_outputs`: typing in the field `goal` changes the prompt; `(output of build)` is there; a right-to-left override character is written out.
  - `an_earlier_choice_shows_its_own_prompt`, and has no result buttons.
  - `a_double_click_chooses_once`.
  - `results_are_in_sight_with_a_long_prompt`: 500 lines, wide and narrow (500 points).
  - `the_editor_comes_back_as_it_was`: selection, zoom and undo after `Close dry run`.
  - `a_question_covers_it`: with a question open, no result can be pressed.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-gui -E 'test(test_workflow_dry_run_gui::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-gui -E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(gui): step through a workflow in a dry run`

### Task 5: The keyboard, windows and screen readers

**Files:**
- Modify: `crates/codemason-gui/src/panels/workflow_editor/keyboard.rs`, `workflow_editor/dry_run.rs`
- Test: `crates/codemason-gui/tests/test_workflow_dry_run_gui.rs`

**Interfaces:**
- Consumes: Task 4.
- Produces: nothing for later tasks.

During a dry run `home` is the path list. `take_pane_keys` still takes the keys of `document_key` and `step_key`, and they give no command. The id of a result button has the number of choices in it, so a focus never stays on a button that now means another step. A `repeat` of Enter or Space on a result is dropped before the button sees it.

- [ ] **Step 1: Write the failing tests:**
  - `walks_to_the_end_by_keyboard`: only keys, from the editor's step list to `The run would complete`; `Back`, `Restart` and `Close dry run` are reached with Tab.
  - `enter_walks_the_good_path`, and then the path list has the focus.
  - `a_held_key_chooses_once`.
  - `arrows_pass_a_step_that_is_there_twice`.
  - `editor_keys_do_nothing`: `Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y`, `Ctrl+S`, `Delete`, `Backspace`, `Alt` with each arrow: text, file and path stay, and the prompt stays empty.
  - `typed_text_does_not_reach_the_prompt`, from the list, a result button and an input field.
  - `works_in_a_window`: a workflow in its own window has a dry run while the main tab edits another file.
  - `every_control_has_a_name`: the list is `Path so far`, each result is a button named by its exit, and the end is announced as text.
- [ ] **Step 2: Run** the file as in Task 4. Expected: the new tests fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-gui -E 'test(workflow) + test(panel_window)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(gui): a dry run by keyboard, and in workflow windows`

### Task 6: Documentation and the checks of the whole branch

**Files:**
- Modify: `SPEC.md` (19H.8: a part `**Dry run.**` after `**Problems.**`, the buttons under `**Layout.**`, and the last limit, which then names only drafting), `QUICKSTART.md` (the workflow section), `GUI-QUICKSTART.md` (workflow windows: one sentence), `CHANGELOG.md`, `docs/plans/VISUALWORKFLOW.md` (status of phase 3: the editor is merged, the dry run built, drafting open), the status line of the spec
- Test: none new

- [ ] **Step 1: Write the documentation.** SPEC.md states what is not shown: permissions, time and cost.
- [ ] **Step 2: Run the checks,** at most 4 build jobs at once and long output to a file: `cargo fmt --check`; `cargo clippy --workspace --all-targets`; the dead-code lint and `cargo doc` with `-D warnings` as in `.github/workflows/ci.yml`; `scripts/check-security-unwraps.sh`, `scripts/check-silent-errors.sh`, `scripts/check-test-env-isolation.sh`; `python3 scripts/check-doc-links.py`; the tests of `codemason-workflow`, and those matching `workflow`, `quit` and `panel_window` in the other three crates. Expected: all pass, and `git status` is clean after them.
- [ ] **Step 3: Commit** `docs: the dry run of a workflow`

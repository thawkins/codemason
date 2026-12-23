# Workflow Editor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Create, change, save and run a workflow in the app, by mouse or keyboard, while only the edited part of the file's text changes.

**Architecture:** `codemason-workflow` turns a text and an edit into a new text: it makes the edit on the parsed `Workflow`, splices the differences into the text, and refuses unless the result parses to that same value. `codemason-agent` reads, checks and saves the file. `codemason-app-core` owns the open document and runs file work in the background, as the live view does. `codemason-gui` draws it on the canvas it shares with the live view.

**Tech Stack:** Rust 2024, egui 0.37 (`egui::Scene`, craft-ui docking), tokio, serde_json, similar (through `diff_view`), cargo nextest, egui_kittest.

**Spec:** `docs/superpowers/specs/2026-12-23-workflow-editor-design.md` (approved 2026-12-23). Read it with this plan.

## Global Constraints

- No new dependency, and no new `serde_json` feature. `codemason-workflow` keeps only `serde`, `serde_json` and `thiserror`, and does no I/O.
- The file format does not change. Existing version 1 files keep running.
- No agent tool, event or timer may open, change, save or start anything in the editor. Only a person's press or command does.
- Never lose a person's text without asking. Exceptions: a crash, Ctrl+C or a stop signal, a system logout.
- No file read, file write or agent lookup on the draw thread.
- GUI from `codemason_gui::material` and `Palette::m3`; a missing component is added there with a test. State and problems are shown by icon and text as well as colour. File text is drawn literally.
- Every action works by keyboard. A key typed in the editor never reaches the prompt; its controls register with `panels::keyboard_owner`.
- Tests live in each crate's `tests/`, one `test_*.rs` per unit, added to that crate's `tests/all.rs`. No inline `#[cfg(test)]` modules.
- See each new test fail before the code makes it pass. Never weaken an existing assertion.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'` per task, not the workspace. Capture long output in a file under `target/temp/`.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` clean before each commit.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, ASCII only.
- Tests write only under `target/temp/` or a temp dir; tests touching env or cwd take `crate::global_env_lock()`.
- Commit locally on `claude/workflow-editor` only. Do not push.

## Review Focus

1. **A field holds text that cannot be stored yet**, such as `12x` in a timeout. The field keeps it and says why, and Save and Run are refused naming that field, so it is not dropped unseen. Tests in Tasks 5 and 9.
2. **A person chooses `Discard` when quitting, then `Cancel` in the quit question.** The app goes on, so the changes must still be there. Test in Task 10.
3. **The file changes again while the difference is on screen.** `Overwrite` replaces only the version that was shown; a newer one is shown first. Test in Task 4.
4. **The focused session moves to another project with the editor open.** The document stays open and saves to its own file; Run is unavailable and says why. Test in Task 6.
5. **A person types on while a save is running.** The save stores the text it started with; what was typed since stays and counts as unsaved. Test in Task 6.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-workflow/src/validate.rs` | The three "fix first" items |
| `crates/codemason-workflow/src/splice.rs` (new) | Put the difference of two JSON values into a text |
| `crates/codemason-workflow/src/edit.rs` (new) | The edits, and the safety net |
| `crates/codemason-agent/src/workflow/files.rs` (new) | Open, check and save one workflow file |
| `crates/codemason-agent/src/workflow/discovery.rs`, `service.rs` | Shared checks; service methods for the above |
| `crates/codemason-app-core/src/workflow_editor.rs` (new) | The open document: text, undo, selection, problems |
| `crates/codemason-app-core/src/app/workflow_editor.rs` (new) | Opening, saving, running and asking, on `App` |
| `crates/codemason-gui/src/panels/workflow_canvas.rs` (new, moved code) | The graph both panes draw |
| `crates/codemason-gui/src/panels/workflow_editor.rs` and `workflow_editor/settings.rs` (new) | The pane; its settings panel |
| `crates/codemason-gui/src/dialogs/workflow_editor.rs` (new) | Unsaved changes, changed on disk, start |

---

### Task 1: Fix validation first

**Files:** Modify `crates/codemason-workflow/src/validate.rs`. Test: `crates/codemason-workflow/tests/test_validate.rs`.

**Interfaces - Produces:** no signature change; `validate` returns the issues below.

Three commits, each with its own test seen failing first.

- [ ] **Step 1:** Test `version_other_than_1_is_an_error`: a parsed workflow with `version = 2` set in code gives an `Error`, step `None`, message `unsupported workflow version 2 (expected 1)`. Implement, run, commit `fix: validate checks the workflow version`.
- [ ] **Step 2:** Test `link_from_unknown_step_is_reported_on_its_target`: `{from: "ghost", on: "done", to: "a"}` gives `step == Some("a")`; with both ends unknown, `step == None`. The message stays `link from unknown step ...`. Implement, run, commit `fix: a link from an unknown step names the step it leads to`.
- [ ] **Step 3:** Test `empty_text_is_a_warning`: for an agent, a command, an agent check, a command check and an approval whose text is empty or only whitespace, exactly one `Warning` on that step: `prompt is empty`, `run is empty` or `message is empty`. A role check without a prompt keeps its existing error and gets no warning. Implement, run, commit `fix: warn about an empty prompt, command or message`.
- [ ] **Step 4:** Run `cargo nextest run -p codemason-workflow` and `cargo nextest run -p codemason-agent -E 'test(test_workflow)'`. Expected: PASS.

### Task 2: Change part of a JSON text

**Files:** Create `crates/codemason-workflow/src/splice.rs`; modify `lib.rs`. Test: `tests/test_splice.rs`.

**Interfaces - Produces:**

```rust
/// Change `text`, whose value is `old`, so that its value becomes `new`.
pub fn splice(text: &str, old: &Value, new: &Value, renames: &[Rename]) -> Result<String, SpliceError>;
/// The member `from` of the object at `path` is now called `to`.
pub struct Rename { pub path: Vec<String>, pub from: String, pub to: String }
pub enum SpliceError { Syntax { offset: usize }, Duplicate(String), NotAsExpected }
```

`splice` does not require that `text` spells out all of `old`: a member that `old` has and the text lacks is a default. It is left out while `old` and `new` agree, and only the parts of it that differ are inserted.

Rules the tests pin:
- Text outside the changed values is copied byte for byte: spaces, line endings, byte-order mark, number spelling, escapes.
- An inserted member goes last in its object. It copies the text's own style: indent unit, newline kind, and one line when the object is on one line. Without a sibling to copy, two spaces per level.
- Removing a member or element also removes its comma and its line. An object or array that becomes empty is `{}` or `[]`.
- A whole number is written without `.0`. A non-ASCII character is written as itself.
- Arrays are compared from both ends: the equal start and end stay untouched and the middle is replaced element by element.
- A key that occurs twice in an object that has to change is `Duplicate`.
- The result is parsed; if its value, with defaults taken from `new`, is not `new`, the result is `NotAsExpected`.

- [ ] **Step 1: Write the failing tests,** each comparing whole strings: `no_change_is_identical` (pretty, tabs, CRLF, one-line, byte-order mark), `replaces_only_the_value`, `inserts_after_the_last_member`, `inserts_into_an_empty_object`, `removes_first_middle_last_and_only_member`, `renames_a_key_in_place`, `appends_and_removes_array_elements`, `omitted_defaults_stay_omitted`, `inserts_only_the_changed_limit`, `quotes_braces_and_escapes_inside_strings`, `escaped_key_is_found` (`"\u0061"` is `a`), `duplicate_key_is_refused`, `deeply_nested_text_does_not_overflow` (as deep as `serde_json` parses).
- [ ] **Step 2:** Add `random_changes_give_the_expected_value`: a small seeded generator in the test (no new dependency), 2,000 pairs of random values and random spacing; `from_str(splice(..)) == new`, and unchanged members keep their exact text.
- [ ] **Step 3: Run** `test(test_splice::)`. Expected: FAIL, `splice` not found.
- [ ] **Step 4: Implement** a scanner that yields the byte range of each member's key and value and of each element, then a recursive comparison that collects replacements and applies them from the end of the text backwards.
- [ ] **Step 5: Run.** Expected: PASS. **Commit** `feat: change part of a JSON text in place`

### Task 3: The edits

**Files:** Create `crates/codemason-workflow/src/edit.rs`; modify `lib.rs`, `template.rs`. Test: `tests/test_edit.rs`.

**Interfaces**
- Consumes: `splice`, `Rename`, `layout()`.
- Produces:

```rust
pub enum Edit {
    AddStep { id: String, step: Step, role: Option<(String, Role)>, at: Option<[f64; 2]> },
    DeleteStep { id: String },
    RenameStep { from: String, to: String },
    SetStep { id: String, step: Step },
    AddLink(Link),
    DeleteLink(Link),
    MoveSteps(BTreeMap<String, [f64; 2]>),
    Arrange,                                   // removes `layout`
    SetName(String),
    SetDescription(String),
    SetLimits(Limits),
    SetInput { name: String, input: Input },   // adds or replaces
    DeleteInput { name: String },
    RenameInput { from: String, to: String },
    SetRole { name: String, role: Role },
    DeleteRole { name: String },
    RenameRole { from: String, to: String },
}
pub struct Edited { pub text: String, pub workflow: Workflow }
pub fn apply(text: &str, edit: &Edit) -> Result<Edited, EditError>;
pub fn new_text(name: &str) -> String;         // pretty, two spaces, ends in a newline
pub fn free_id<'a>(kind: &str, used: impl Iterator<Item = &'a str>) -> String; // agent-1, agent-2, ...
pub enum EditError { Parse(ParseError), Unknown(String), Taken(String), InvalidId(String), DuplicateLink, Splice(SpliceError), Mismatch }
// template.rs
pub fn rename_references(template: &str, from: &Reference, to: &Reference) -> String;
```

- `new_text("x")` is `{ "version": 1, "name": "x", "steps": {} }`, laid out on lines, and parses.
- `apply` parses, changes the `Workflow`, splices, parses the result again, and returns `Mismatch` unless it equals the changed `Workflow`.
- `RenameStep` changes the step's key in place, `links`, `repeat.from`, the `layout` key and references in prompts and messages, but not `run`. `RenameRole` and `RenameInput` do the same for what refers to them.
- `DeleteStep` removes its links and `layout` entry only. `DeleteRole` and `DeleteInput` leave what refers to them.
- An edit that changes nothing returns the same text.

- [ ] **Step 1: Write the failing tests:** one per edit that compares the whole text, plus `rename_updates_every_reference`, `rename_leaves_similar_text_alone` (`{{steps.build2.output}}`, the word `build`, a malformed placeholder, `run`), `rename_to_a_used_or_bad_id_is_refused`, `delete_leaves_repeat_and_templates_for_validation` (and `validate` reports both), `move_changes_only_layout`, `arrange_removes_layout`, `check_form_switch_is_one_edit`, `no_limits_are_written`, `new_text_parses`.
- [ ] **Step 2:** Add `random_edits_keep_the_safety_net`: 1,000 seeded random edits on the example files; each succeeds with `Workflow::parse(text) == workflow`, or fails with the text unchanged. The example files are the JSON in SPEC.md 19H.1, the plan's 5.3 example and three written for the test (CRLF with a byte-order mark, one line, tabs with unusual key order).
- [ ] **Step 3: Run** `test(test_edit::)`. Expected: FAIL. **Step 4: Implement.** **Step 5: Run.** Expected: PASS.
- [ ] **Step 6: Commit** `feat: edit a workflow without rewriting its file`

### Task 4: Open, check and save a file

**Files:** Create `crates/codemason-agent/src/workflow/files.rs`; modify `discovery.rs`, `service.rs`, `workflow/mod.rs`. Test: `crates/codemason-agent/tests/test_workflow_files.rs`.

**Interfaces**
- Consumes: `load_workflow`'s search order and checks, `guard::write_atomic_with`, `guard::reject_symlink_escape`.
- Produces:

```rust
pub struct WorkflowFile { pub name: String, pub path: PathBuf, pub scope: Scope }
pub enum Expected { Text(String), Absent }
pub enum Saved { Written, Changed { on_disk: Option<String> } }
impl WorkflowService {
    pub fn open_file(&self, name: &str) -> Result<(WorkflowFile, String), WorkflowError>;
    pub fn new_file(&self, name: &str) -> Result<WorkflowFile, WorkflowError>; // writes nothing
    pub fn load_file(&self, file: &WorkflowFile, text: &str) -> Result<LoadedWorkflow, WorkflowError>;
    pub fn agent_names(&self) -> Vec<String>;  // built-in, configured and custom, as `agent_exists` knows them
}
pub fn save_file(file: &WorkflowFile, text: &str, expected: &Expected) -> Result<Saved, WorkflowError>;
/// The checks of `load_workflow` on a parsed workflow, without I/O.
pub fn check(workflow: &Workflow, file_name: &str, is_agent: impl Fn(&str) -> bool) -> Vec<Issue>;
```

- `open_file` finds the file as `load_workflow` does, and returns text that need not parse.
- `new_file` picks the nearest project `.codemason/workflows`, or that folder under the service's folder, and refuses a name that exists there. A user file of that name is no obstacle.
- `load_file` finds the workflow by name again and is `Refused` unless it is this path with exactly this text.
- `save_file`: `Absent` creates the file with `create_new` and the system's default permissions, removing it again if writing fails. `Text` compares the file on disk first, then replaces it through `write_atomic_with`, setting the old permissions on the temporary file before the rename. A link is resolved, and the resolved target is what gets replaced.
- `save_file` refuses (`WorkflowError::Refused`) a read-only file, a path that is not a regular file, a link that leaves the file's workflows folder, and, for a project file, a workflows folder that itself leads out of the project.

- [ ] **Step 1: Write the failing tests:** `open_finds_the_same_file_as_run`, `open_returns_text_that_does_not_parse`, `new_refuses_a_used_name_and_writes_nothing`, `save_creates_the_folder`, `create_never_replaces_a_file`, `save_reports_a_changed_file` and `..._a_deleted_file` (nothing written), `overwrite_replaces_only_the_version_that_was_shown`, `save_keeps_permissions` (Unix: 0644 and 0755), `new_file_has_default_permissions` (Unix), `read_only_file_is_refused`, `link_inside_the_folder_stays_a_link`, `link_out_of_the_folder_is_refused`, `linked_workflows_folder_out_of_the_project_is_refused`, `load_file_refuses_other_text_and_a_shadowed_file`, `check_reports_what_load_reports`.
- [ ] **Step 2: Run** `test(test_workflow_files::)`. Expected: FAIL. **Step 3: Implement,** with `load_workflow` calling `check` so that there is one set of rules.
- [ ] **Step 4: Run** `test(test_workflow_files::) + test(test_workflow_discovery::)`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: open and save workflow files safely`

### Task 5: The open document

**Files:** Create `crates/codemason-app-core/src/workflow_editor.rs`; modify `lib.rs` and `workflow_pane.rs` (make `Graph::new` `pub(crate)`). Test: `crates/codemason-app-core/tests/test_workflow_document.rs`.

**Interfaces**
- Consumes: `Edit`, `apply`, `check`, `WorkflowFile`, `Graph`.
- Produces:

```rust
pub struct Document { /* private */ }
pub enum Selection { Workflow, Step(String), Link(Link) }
impl Document {
    pub fn open(file: WorkflowFile, text: String, agents: Vec<String>) -> Result<Self, ParseError>;
    pub fn create(file: WorkflowFile, agents: Vec<String>) -> Self;
    pub fn file(&self) -> &WorkflowFile;
    pub fn text(&self) -> &str;
    pub fn workflow(&self) -> &Workflow;
    pub fn graph(&self) -> &Graph;
    pub fn issues(&self) -> &[Issue];
    pub fn selection(&self) -> &Selection;
    pub fn select(&mut self, selection: Selection);
    /// `field` names the text field typed in, so that its presses are one undo step.
    pub fn edit(&mut self, edit: &Edit, field: Option<&str>) -> Result<(), EditError>;
    pub fn end_typing(&mut self);
    pub fn undo(&mut self) -> bool;
    pub fn redo(&mut self) -> bool;
    pub fn is_unsaved(&self) -> bool;            // text differs from the saved text, or a field is unfinished
    pub fn add_step(&mut self, kind: StepKind) -> Result<(), EditError>; // and selects it
    pub fn move_step(&mut self, id: &str, to: [f64; 2]) -> Result<(), EditError>;
    pub fn set_unfinished(&mut self, field: &str, why: Option<String>);
    pub fn unfinished(&self) -> Option<(&str, &str)>;
    pub fn can_run(&self) -> Result<(), String>; // the reason is shown on the disabled button
}
pub enum StepKind { Agent, Command, Check, Approval }
```

- Undo entries are whole texts, at most 200, dropping the oldest. An edit after an undo clears redo. Undo and redo end typing, and select nothing that no longer exists.
- `add_step` uses `free_id`, and the first role, or adds `worker` with agent `general`. It stores a position only when the file has a `layout`, in a place free of other cards.
- `move_step` rounds to whole points and stores the position of every step that has none.
- `create` counts as unsaved until its first save.
- The graph is worked out again only when steps, links or layout changed.

- [ ] **Step 1: Write the failing tests:** `undo_restores_the_exact_text`, `typing_in_one_field_is_one_step`, `another_field_starts_a_new_step`, `edit_after_undo_clears_redo`, `undo_goes_back_past_a_save`, `undoing_to_the_saved_text_is_not_unsaved`, `refused_edit_changes_nothing`, `first_agent_step_brings_a_role`, `new_step_avoids_other_cards`, `first_move_pins_every_step`, `renaming_the_selected_step_keeps_it_selected`, `unfinished_field_blocks_save_and_run_by_name`, `run_needs_saved_text_without_errors_but_allows_warnings`, `wrong_name_is_a_problem_that_set_name_fixes`.
- [ ] **Step 2: Run** `test(test_workflow_document::)`. Expected: FAIL. **Step 3: Implement.** **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat: keep an open workflow with undo and its problems`

### Task 6: Opening, saving and running in the app

**Files:** Create `crates/codemason-app-core/src/app/workflow_editor.rs`; modify `app.rs` (commands that run during a turn), `init.rs`, `housekeeping.rs`, `pending.rs`, `quit.rs`, `session_ops.rs`, `shortcuts.rs`, `slash.rs`, `slash/workflow.rs`. Test: `crates/codemason-app-core/tests/test_workflow_editor.rs`.

**Interfaces**
- Consumes: Tasks 4 and 5, `link_workflow_run`, `open_workflow_pane`.
- Produces `App::workflow_editor: Box<WorkflowEditor>` and:

```rust
pub struct WorkflowEditor {
    pub shown: bool, pub raise: bool,
    pub document: Option<Document>,
    pub found: Vec<WorkflowInfo>,            // for the start screen
    pub question: Option<Question>,
    pub error: Option<String>,
    /* running work */
}
pub enum Question {
    Unsaved(Next),                                       // Save, Discard, Cancel
    Changed { on_disk: Option<String>, diff: FileDiff }, // Overwrite, Load from disk, Cancel
    Start { loaded: LoadedWorkflow, inputs: BTreeMap<String, String> },
}
pub enum Next { Close, Open(String), New(String), Quit }
pub enum Answer { Save, Discard, Overwrite, LoadFromDisk, Start, Cancel }
impl App {
    pub fn open_workflow_editor(&mut self);              // start screen, or the open document
    pub fn edit_workflow(&mut self, name: String);
    pub fn new_workflow(&mut self, name: String);
    pub fn save_workflow(&mut self);
    pub fn run_edited_workflow(&mut self);               // asks `Start` first
    pub fn close_workflow_editor(&mut self);
    pub fn answer_workflow_question(&mut self, answer: Answer);
    pub fn workflow_editor_busy(&self) -> bool;
}
```

- Commands `/workflow edit <name>` and `/workflow new <name>`, both also during a turn; action `workflow.edit`, titled `Edit Workflow`. Without a name `edit` opens the start screen. Command help and completion list them.
- One background task at a time; housekeeping adopts its result. `has_pending_work` covers it.
- `save_workflow` keeps a copy of the text it writes; on success that copy becomes the saved text. After `Save` answered `Unsaved(next)`, `next` goes on only when the save was written.
- `Discard` before `Quit` keeps the document until the app really stops; `quit_confirm_cancel` leaves it open and unsaved. `request_quit` asks `Unsaved(Quit)` first when there are unsaved changes, and brings the pane to the front.
- Starting calls `load_file` twice: before the question, and again on `Start`. Changed text on disk becomes `Changed`. Inputs are resolved with `resolve_inputs`; a missing one keeps the question open and says which. The new run opens in the Workflow pane.
- A file that does not parse shows its error and path, with no document.

- [ ] **Step 1: Write the failing tests:** `edit_command_opens_the_file`, `edit_works_during_a_turn`, `new_command_writes_nothing_until_saved`, `opening_another_asks_about_unsaved_changes`, `failed_save_does_not_go_on`, `typing_during_a_save_stays_unsaved`, `changed_file_asks_with_its_difference`, `load_from_disk_can_be_undone`, `quit_asks_first`, `discard_then_not_quitting_keeps_the_changes`, `run_asks_before_anything_starts`, `run_starts_the_text_on_screen_and_shows_the_run`, `run_refuses_a_file_changed_after_the_question`, `run_is_unavailable_from_another_folder`, `broken_file_shows_its_error`, `no_agent_tool_names_the_editor` (no registered tool reaches these methods).
- [ ] **Step 2: Run** `test(test_workflow_editor::)`. Expected: FAIL. **Step 3: Implement.**
- [ ] **Step 4: Run** `test(test_workflow_editor::) + test(test_workflow_command::) + test(test_workflow_pane::)`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: open, save and run workflows from the editor's state`

### Task 7: One canvas for both panes

**Files:** Move `panels/workflow/graph.rs` to `panels/workflow_canvas.rs`; modify `panels.rs`, `panels/workflow.rs`, `material/step_card.rs`. Test: `crates/codemason-gui/tests/test_workflow_canvas.rs`, `test_material_step_card.rs`; the existing `test_workflow_panel_gui.rs` stays as it is.

**Interfaces - Produces:**

```rust
pub struct Canvas<'a> {
    pub slot: &'static str,                 // each pane keeps its own view
    pub shown: &'a str,                     // refits when this changes: run id or file path
    pub graph: &'a Graph,
    pub cards: Vec<(&'a str, StepCard<'a>)>,
    pub selected: Option<&'a str>,
    pub selected_link: Option<&'a Link>,
    pub fit: bool,
    pub exits: Option<&'a [Exit]>,          // of the selected step; `None` is view-only
}
pub enum CanvasEvent { Select(String), SelectLink(Link), SelectNothing, Move { id: String, to: [f64; 2] }, Connect { from: String, on: Exit, to: String } }
pub fn canvas(ui: &mut egui::Ui, palette: &Palette, canvas: &Canvas<'_>) -> Option<CanvasEvent>;
// material/step_card.rs
pub fn exit_port(ui: &mut egui::Ui, palette: &Palette, rect: Rect, exit: &str) -> Response;
```

- [ ] **Step 1: Move the code only,** with the live view calling `canvas` with `exits: None`. Run `test(test_workflow_panel_gui::)`, unchanged. Expected: PASS. Commit `refactor: share the workflow canvas`.
- [ ] **Step 2: Write the failing tests:** `dragging_a_card_reports_its_new_place` (also when zoomed out), `the_view_stays_while_a_card_is_dragged`, `dragging_an_exit_to_a_card_connects_them`, `dropping_an_exit_on_nothing_does_nothing`, `clicking_a_link_selects_it`, `view_only_canvas_drags_nothing`, and in the step card file `exit_port_shows_its_name`.
- [ ] **Step 3: Implement.** The selected card shows its exits as labelled ports below it. While a card is dragged, only the card moves and its links are drawn as plain curves; the routes are worked out again on release. A line follows the pointer from a port, and the card under it is marked. Dragging the background still pans.
- [ ] **Step 4: Run** the three files. Expected: PASS. **Commit** `feat: drag steps and links on the workflow canvas`

### Task 8: The editor pane

**Files:** Create `panels/workflow_editor.rs`; modify `panels.rs`, `dock.rs`, `shell.rs`. Test: `crates/codemason-gui/tests/test_workflow_editor_gui.rs`, `test_dock.rs`.

**Interfaces**
- Consumes: Tasks 5 to 7.
- Produces: `PaneId::WorkflowEditor` (label `Editor`, default permissions, wanted while `app.workflow_editor.shown`; `close_in_app` calls `close_workflow_editor`, so it can stay open); `pub fn workflow_editor_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette)`; public label constants for every control.

- [ ] **Step 1: Write the failing tests:**
  - `build_a_workflow_by_keyboard`: from `/workflow new demo`, with keys only, add a command and an approval, move one card, and save. Linking joins this test in Task 9.
  - `palette_adds_and_selects_a_step`, `dragging_a_card_is_one_undo_step`, `delete_removes_the_selected_step_or_link`, `delete_in_a_text_field_does_not`, `undo_and_redo_keys_and_buttons`, `problems_show_on_the_step_and_in_the_count`, `arrange_and_fit`, `start_screen_lists_workflows_and_makes_a_new_one`, `error_screen_names_the_file`, `no_key_reaches_the_prompt`, `narrow_pane_keeps_every_control_reachable` (280 points wide).
  - In `test_dock.rs`: `editor_opens_right_of_the_chat_with_the_chat_visible`, `editor_can_be_moved_out_and_back`, `older_layout_without_the_editor_loads`, `closing_with_unsaved_changes_keeps_the_pane`.
- [ ] **Step 2: Run** both files. Expected: the new tests FAIL.
- [ ] **Step 3: Implement the dock parts.** The default layout splits the Messages group and puts the editor on its right. Extend the default-layout assertions in `test_dock.rs`; keep the old saved-layout fixture as it is.
- [ ] **Step 4: Implement the pane:** top row, palette, step list, canvas, and a placeholder region for the settings. The step list is one Tab stop, as in the live view; `Alt` with an arrow key moves the selected card by 20 points. `Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y` and `Ctrl+S` (`Cmd` on macOS) are taken before the text fields and the window see them, only while the editor has the keyboard. In a narrow pane the regions are stacked and scroll.
- [ ] **Step 5: Run** both files. Expected: PASS. **Commit** `feat: a pane to edit workflows`

### Task 12: Transcript and Workflow tabs

Built after Task 8 and before Task 9. Replaces the placement of Task 8 (`PaneId::WorkflowEditor`, right of the chat). See "Two tabs" in the spec.

**Files:** Modify `dock.rs`, `shell.rs`, `keys.rs`, `panels/workflow.rs`, `panels/workflow_editor.rs`, `panels/workflow_editor/keyboard.rs`; in `codemason-app-core` `shortcuts.rs`, `workflow_pane.rs`, `app/workflow_pane.rs`, `app/workflow_editor.rs`. Test: `test_dock.rs`, a new `crates/codemason-gui/tests/test_workflow_tabs_gui.rs`, and the existing workflow and editor tests.

**Interfaces - Produces:** one `PaneId::Workflow`, always in the layout, beside `PaneId::Messages` (label `Transcript`; its stored name does not change); actions `view.transcript` (`Alt+1`, `Cmd+1`) and `view.workflow` (`Alt+2`, `Cmd+2`); the choice `Edit` or `Run` in app-core state.

- [ ] **Step 1: Write the failing tests:** `transcript_and_workflow_are_tabs_above_the_prompt`, `alt_1_and_alt_2_switch_the_tab_and_the_keyboard` (from the prompt, the step list, a card, a text field, the live view and the sidebar), `choosing_a_tab_by_mouse_moves_the_keyboard`, `a_press_on_the_prompt_keeps_the_workflow_in_front`, `the_keys_do_nothing_under_a_dialog`, `commands_open_the_right_side_of_the_tab`, `edit_and_run_keep_their_state`, `no_active_workflow_is_said_in_the_middle` (both sides, in a wide and a narrow tab), `a_finished_run_is_not_active_until_chosen`, `close_closes_the_file_and_not_the_tab`, `older_layouts_get_the_tab_beside_the_transcript_once`, `the_tab_can_be_moved_out_and_stays_there`, `a_covered_tab_reads_nothing_and_takes_no_key`.
- [ ] **Step 2: Run.** Expected: FAIL. **Step 3: Implement.** Remove what only the separate editor pane needed. Assertions of Task 8 and of the live view that state the old placement are replaced by the new rule and listed in the report; every other assertion stays.
- [ ] **Step 4: Run** the whole `codemason-gui` and `codemason-app-core` crates and every `scripts/check-*`. Expected: PASS. **Commit** `feat: the transcript and the workflow are two tabs`

### Task 9: The settings panel

**Files:** Create `panels/workflow_editor/settings.rs`. Test: `crates/codemason-gui/tests/test_workflow_settings_gui.rs`; extend `build_a_workflow_by_keyboard`.

**Interfaces**
- Consumes: `Document::edit`, `set_unfinished`, `material::{text_field, select, segmented, checkbox, button}`.
- Produces: `pub(super) fn settings_ui(ui: &mut egui::Ui, document: &mut Document, palette: &Palette)`.

Contents by selection:
- **Step:** id, and by type: role, prompt, command, message, timeout in seconds; for a check its form (agent or command) and repeat (step to return to, most attempts 2 to 10). Then its links: each exit with its targets, `Remove`, and a target picker with `Add link`. Then its problems in full.
- **Link:** from, exit, to, and `Remove`.
- **Nothing:** description, inputs (name, required, default), roles (name, agent from `agent_names`, model) and limits, and the problems of the workflow as a whole, with `Use the file name` for a wrong name.

- [ ] **Step 1: Write the failing tests:** `every_field_of_every_step_type_is_stored`, `clearing_an_optional_field_removes_it`, `id_is_renamed_on_enter_or_leaving_and_a_bad_one_says_why`, `bad_number_stays_in_the_field_and_blocks_save`, `selecting_another_step_keeps_the_unfinished_warning`, `check_form_switch_is_undone_in_one_step`, `add_and_remove_a_link_by_keyboard`, `roles_and_inputs_are_renamed_with_their_references`, `an_agent_that_is_not_known_stays_shown`, `use_the_file_name_fixes_the_problem`, `settings_text_is_literal`. Extend `build_a_workflow_by_keyboard` to link the two steps, type the command and rename a step.
- [ ] **Step 2: Run** `test(test_workflow_settings_gui::) + test(test_workflow_editor_gui::)`. Expected: FAIL. **Step 3: Implement.** An id, role or input name is applied on Enter or on leaving the field; other text at every press. **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat: settings for steps, links, roles, inputs and limits`

### Task 10: The three questions

**Files:** Create `dialogs/workflow_editor.rs`; modify `dialogs/mod.rs`, `shell.rs`. Test: `crates/codemason-gui/tests/test_workflow_editor_dialogs_gui.rs`, `test_quit_confirm_gui.rs`.

**Interfaces**
- Consumes: `Question`, `Answer`, `diff::full_diff_ui`, `render::steps`, `render::warnings`.
- Produces: `pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette)`, and its part in `dialogs::mod`'s "is a dialog open" checks.

- [ ] **Step 1: Write the failing tests:** `unsaved_question_save_discard_cancel` (for closing, opening another and quitting), `escape_is_cancel`, `window_close_asks_about_unsaved_changes_first`, `discard_then_cancel_quit_keeps_the_changes`, `difference_shows_both_versions`, `deleted_file_says_so`, `start_lists_agents_commands_and_warnings`, `start_needs_its_required_inputs`, `enter_in_an_input_field_does_not_start`, `long_lists_scroll_and_keep_the_buttons_visible`. Extend `build_a_workflow_by_keyboard` to press `Start`.
- [ ] **Step 2: Run.** Expected: FAIL. **Step 3: Implement** with `material::dialog`. The first focus is on the button that loses nothing: `Save`, `Cancel` and, for `Start`, the first input or `Cancel`. **Step 4: Run** the four editor test files and `test(test_quit_confirm_gui::)`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: ask before losing changes and before starting a workflow`

### Task 11: Check it for real and document it

**Files:** Modify SPEC.md (19H, new 19H.8 Editor), QUICKSTART.md, CHANGELOG.md, `docs/plans/VISUALWORKFLOW.md` (phase 2 merged; phase 3 split, first part built), and the command table in SPEC.md.

- [ ] **Step 1:** Drive the real `Shell` and `App` in the window test harness, with scratch app data under `target/temp/` and no model: make a workflow of commands and an approval, save, run, watch it, change the file outside, and answer the question. Switch with `Alt+1` and `Alt+2`. Look at screenshots of the tab wide, narrow, empty and in both themes. No window opens on the user's desktop, and the user's own config is not used.
- [ ] **Step 2:** Write the documents. Say what the editor does not do.
- [ ] **Step 3: Commit** `docs: describe the workflow editor`
- [ ] **Step 4:** After the final whole-branch review and its fixes, once: `cargo fmt --check`; `cargo clippy --workspace --all-targets`; `cargo nextest run --no-fail-fast` for `codemason-workflow`, `codemason-agent`, `codemason-app-core`, `codemason-gui` and the root package; `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`; every `scripts/check-*`. Expected: all clean.
- [ ] **Step 5:** Ask the user to try it in the real window, with the exact command.

# Workflow Drafting Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The agent a person chats with in the desktop app can hand over a new workflow, unsaved, or a list of changes to an open one, which the person accepts or refuses as a whole.

**Architecture:** A pure `Proposal` in `codemason-workflow` holds the changes and the effect that each one had; accepting makes them again on the present text and requires the same effects. Three tools in `codemason-agent` reach the editor through a trait that only the app implements. File lookups and checks run in the tool's task; the app's thread only compares the text and takes the result over. The proposal lives in the open `Document`, so it ends with it.

**Tech Stack:** Rust 2024, tokio, the egui/eframe 0.37 fork, egui_kittest, cargo nextest. No new dependency.

**Spec:** [`docs/superpowers/specs/2026-12-28-workflow-drafting-design.md`](../specs/2026-12-28-workflow-drafting-design.md)

It is one pull request. Tasks 1 and 2 change nothing that a person sees.

## Decisions that the spec leaves open

The user approves these with the plan.

| Case | Decision |
| --- | --- |
| When an item "no longer fits" | Its effect on steps, links, inputs, roles, description or limits is not exactly the one that was shown. Moving a card is no effect |
| An item that changes nothing | The whole list is refused, and the agent is told which item |
| A name that is being typed when `Accept` is pressed | Is used first, as with `Save` |
| `Load from disk` while a proposal waits | The proposal stays; `Accept` checks it against the loaded text |
| Restarting the app | Drafts, proposals and their lines in the transcript are gone, as pending questions are |
| How the agent hears of a decision | A marked note behind the text of the next message the person types in that session. Auto-fix and other automatic messages do not carry it |

## Global Constraints

- The trait has no function that saves, runs, accepts, refuses or answers a question. No tool, event or timer calls `accept_workflow_proposal`, `save_workflow`, `run_edited_workflow` or `answer_workflow_question`.
- The runner and the file format are not changed.
- Tool names, exactly: `workflow_read`, `workflow_draft`, `workflow_propose`. Permission category: `workflow:draft`, allowed without asking by default; a rule of the user can refuse it.
- Texts, exactly: `Accept`, `Refuse`, `Show on canvas`, `Show`, `Open in a window`, `Discard`, `new`, `changed`, `removed`, `The agent proposes 3 changes` (`1 change`), `draft ready`, `proposal waiting`.
- At most 50 steps in a draft or in the result of a proposal, and 256 KiB of text. A tool waits at most 10 seconds for the editor; a request that timed out is not carried out later.
- Sub-agents, teammates, workflow steps, scheduled and triggered runs, `cdmn run`, the server, sessions on another machine and sessions that use a sandbox do not have the tools, and a call from there is refused.
- A draft or proposal never takes the keyboard and never brings a tab to the front.
- Text from a workflow is drawn literally, with hidden characters written out (`crate::written_out`). Text given to the agent is marked as data.
- `cargo fmt` after every `.rs` edit; clippy without warnings; `///` docs; ASCII only; no new `unsafe`; no production `.unwrap()` or `.expect()`; no new crate in the lockfile.
- Tests go in `tests/test_*.rs`, with a `mod` line in `tests/all.rs`. They write only under `target/temp/` or a temporary directory, and pass on Windows. No existing assertion is changed. Every new test is seen to fail without its change.
- Material components (`codemason_gui::material`) before plain egui widgets.
- No run with a real model without the user's word.

## Facts the tasks rely on

Read in the code at `254039d3`.

- `edit::apply(text, &Edit)` makes one edit and keeps the rest of the text. `DeleteStep` also removes links; the three renames rewrite references. `Document::replace_text` sets a whole text as one undo step, and drops unfinished fields and the dry run.
- `discovery::check(workflow, file_name, is_agent)` is what a run checks. `Document` keeps its result as `issues()`. Checking a long chain is slow, so it does not belong on the app's thread for text that is not shown yet.
- `WorkflowService::{new_file, open_file, finds_file, agent_names}` read the disk. The app calls them through `blocking`.
- `INTERACTIVE_TOOLS` (`session/permissions.rs`) are hidden from and denied to every run with `AgentMode::Subagent`: sub-agents, teammates, team leaders, scheduled jobs.
- A tool call of a sandbox session goes to the sandbox, which refuses a tool without an adapter. `TurnToolFilters`, `turn_tool_definitions` and the prompt's tool list in `loop_steps.rs` decide what is offered; `filter_forge_tools` is the model for a filter there.
- A permission without a rule is asked about. `agent::default_permissions` has the default rules.
- A tool that is registered gets its lazy-loading bundle from its category: `workflow`.
- An event on the bus wakes the window and reaches `App::handle_event`. `Event` is matched in `codemason-types/src/event/mod.rs` and `codemason-server/src/sse.rs`.
- The workflow of the main tab follows the selected session; one in a window has a `Home` (session and folder). `open_workflow_window` moves the main tab's workflow and takes the selected session.
- `App::dispatch_message` sends a message; `MessageOrigin::User` is what a person typed, also from the queue. It returns early for a focused sub-agent or team agent.

## Review Focus

1. **The person has typed something since the proposal came**, into a field that it also changes: their text must survive. Tested in Tasks 1 and 4.
2. **A new proposal takes the place of the old one just as `Accept` is pressed:** neither is accepted. Tested in Tasks 4 and 5.
3. **The draft comes from a session of another project** than the selected one: it must not open in the tab. Tested in Task 3.
4. **A prompt of 500 lines, or 50 changes, in a low or narrow pane:** `Accept` and `Refuse` stay in sight, and the whole text can be read. Tested in Task 5.
5. **The editor is busy or the main window is minimized** when the tool calls: the agent gets an answer or a clear timeout, and nothing happens later. Tested in Tasks 2 and 3.

---

### Task 1: `Proposal`, the changes and their effects

**Files:**
- Create: `crates/codemason-workflow/src/proposal.rs`
- Modify: `crates/codemason-workflow/src/lib.rs` (module, re-exports, crate docs)
- Test: `crates/codemason-workflow/tests/test_proposal.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `Edit`, `apply`, `Workflow`.
- Produces:

```rust
/// What the agent sends. JSON: {"op": "add_step", "id": "...", "step": {...}}
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    AddStep { id: String, step: Step }, DeleteStep { id: String },
    RenameStep { from: String, to: String }, SetStep { id: String, step: Step },
    AddLink { from: String, on: Exit, to: String }, DeleteLink { from: String, on: Exit, to: String },
    SetDescription { text: String }, SetLimits { limits: Limits },
    SetInput { name: String, input: Input }, DeleteInput { name: String }, RenameInput { from: String, to: String },
    SetRole { name: String, role: Role }, DeleteRole { name: String }, RenameRole { from: String, to: String },
}

/// One thing that differs after a change; `None` is "not there".
pub enum Effect {
    Step { id: String, before: Option<Step>, after: Option<Step> },
    Link { link: Link, is_added: bool },
    Input { name: String, before: Option<Input>, after: Option<Input> },
    Role { name: String, before: Option<Role>, after: Option<Role> },
    Description { before: String, after: String },
    Limits { before: Limits, after: Limits },
}

pub struct Item { pub change: Change, pub effects: Vec<Effect> }

/// `item` counts from 0.
#[derive(thiserror::Error)] pub enum Misfit {
    Refused { item: usize, source: EditError }, NoEffect { item: usize }, Differs { item: usize }, Empty,
}

impl Proposal {
    pub fn new(text: &str, changes: Vec<Change>) -> Result<(Self, Edited), Misfit>;
    pub fn items(&self) -> &[Item];
    /// The changes made in `text`, all or none. `place` gives a new step its position.
    pub fn apply(&self, text: &str, place: impl FnMut(&Workflow) -> Option<[f64; 2]>) -> Result<Edited, Misfit>;
}

pub enum Mark { New, Changed, Removed }
/// The result with what was removed still in it, to draw.
pub struct Preview { pub workflow: Workflow, pub steps: BTreeMap<String, Mark>, pub links: Vec<(Link, Mark)> }
pub fn preview(before: &Workflow, after: &Workflow) -> Preview;
```

Effects are the difference of the `Workflow` before and after one change, without `layout`. `apply` makes each change in order and compares its effects with the recorded ones: another effect is `Differs`. A renamed step is `Removed` under its old id and `New` under its new one in a `Preview`.

- [ ] **Step 1: Write the failing tests:**
  - `each_operation_reads_from_json`: one JSON object per `op`; an unknown `op` or field is an error; `set_name`, `move_steps` and `arrange` are unknown.
  - `gives_the_same_text_as_the_edits_by_hand`, with unusual spacing and key order in the file, and CRLF.
  - `one_bad_item_refuses_all`: the third of four names an unknown step: `Refused { item: 2, .. }`.
  - `an_item_without_effect_is_refused`, and an empty list is `Empty`.
  - `deleting_a_step_shows_its_links`: one `Step` effect and two `Link` effects.
  - `renaming_shows_rewritten_prompts`: `RenameStep`, `RenameInput` and `RenameRole` each have an effect, with text before and after, for every other step that they change.
  - `an_edit_elsewhere_still_fits`: another step's prompt was edited, a card was moved; the edit is in the result.
  - `an_edit_of_the_same_step_does_not_fit`: `Differs`, for `SetStep`, `DeleteStep`, and a rename whose reference was edited.
  - `a_new_link_to_a_deleted_step_does_not_fit`.
  - `preview_keeps_what_is_removed`: marks of a new, a changed, a removed step, and of a new and a removed link.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-workflow -E 'test(test_proposal::)'`. Expected: does not compile.
- [ ] **Step 3: Implement `proposal.rs`.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-workflow`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(workflow): a list of changes that fits or is refused`

### Task 2: The three tools

**Files:**
- Create: `crates/codemason-agent/src/workflow/desk.rs` (trait, types, format text), `crates/codemason-agent/src/tool/workflow_draft.rs` (the tools)
- Modify: `crates/codemason-agent/src/workflow/mod.rs`, `src/tool/mod.rs` (module; `filter_editor_tools`), `src/session/permissions.rs` (`INTERACTIVE_TOOLS`), `src/session/processor.rs` and `src/session/loop_steps.rs` (the filter), `src/agent/mod.rs` (`default_permissions`)
- Test: `crates/codemason-agent/tests/test_workflow_desk.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `Change`, `Misfit` of Task 1.
- Produces:

```rust
#[async_trait] pub trait WorkflowDesk: Send + Sync {
    async fn open_workflows(&self, asker: &Asker) -> Result<DeskView, DeskError>;
    async fn draft(&self, asker: &Asker, name: &str, workflow: Workflow) -> Result<Vec<Issue>, DeskError>;
    async fn propose(&self, asker: &Asker, name: &str, revision: &str, changes: Vec<Change>) -> Result<Vec<Issue>, DeskError>;
}
pub struct Asker { pub session_id: String, pub working_dir: PathBuf }
pub struct DeskView { pub open: Vec<OpenWorkflow>, pub waiting_draft: Option<String>, pub agents: Vec<String> }
pub struct OpenWorkflow { pub name: String, pub text: String, pub is_unsaved: bool, pub issues: Vec<Issue>, pub proposal: Option<ProposalState> }
pub enum ProposalState { Waiting, Accepted, Refused, Ended }
#[derive(thiserror::Error)] pub enum DeskError {
    NotAvailable, TimedOut, NameUsed(String), NotOpen(String), Outdated, OtherSession, TooLarge,
    /// The errors that would be new.
    Invalid(Vec<Issue>),
    Misfit(#[from] Misfit), Refused(String),
}
pub const MAX_STEPS: usize = 50;
pub const MAX_TEXT: usize = 256 * 1024;
/// 16 hex digits that depend only on the text.
pub fn revision(text: &str) -> String;
pub const FORMAT: &str;   // the file format, every op, and FORMAT_EXAMPLE
pub const FORMAT_EXAMPLE: &str;
/// Register the tools. Only the desktop app calls it.
pub fn register_workflow_tools(registry: &ToolRegistry, desk: Arc<dyn WorkflowDesk>);
pub fn filter_editor_tools(defs: Arc<Vec<ToolDefinition>>, backend: ExecutionBackendKind) -> Arc<Vec<ToolDefinition>>;
```

`create_default_registry` does not register the tools. The filter removes them for every backend but `Local`, wherever `filter_forge_tools` is applied; `load_tools` must not adopt them there either. The tool output of `workflow_draft` and `workflow_propose` ends with: `Handed over. A person decides about it; nothing is saved or run. Do not say that it was done.` `workflow_read` wraps the text of a workflow, its description and its issues in a tag that says that it is data, with the closing tag neutralised as `wrap_output` does.

- [ ] **Step 1: Write the failing tests,** with a stand-in desk that records its calls:
  - `the_default_registry_has_none_of_them`, and after `register_workflow_tools` it has the three, in the bundle `workflow`.
  - `sub_agents_do_not_have_them`: not offered, and a call is denied at dispatch.
  - `a_sandbox_session_does_not_have_them`: `Docker`, `Podman`, `Kubernetes`, `Remote`; the turn's array, the prompt's list and `load_tools`.
  - `a_workflow_step_does_not_have_them`, with the runner's stand-in agents.
  - `they_do_not_ask`, and a `deny` rule for `workflow:draft` refuses them.
  - `the_example_has_no_errors`: `FORMAT_EXAMPLE` parses and `validate` finds nothing.
  - `the_format_names_everything`: every step type, `Exit`, field of `Step`, and `op` is in `FORMAT`.
  - `reading_marks_the_text_as_data`, also with `</` of the tag in a prompt.
  - `reading_without_an_open_workflow_gives_the_format`.
  - `a_revision_depends_on_the_text_only`.
  - `each_error_says_what_to_do`: `Outdated` says to read again, `Misfit` counts from 1 and names the item, `NotOpen` says to ask the person to open it.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-agent -E 'test(test_workflow_desk::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-agent -E 'test(workflow) + test(tool) + test(lazy) + test(permission)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(agent): tools that hand a workflow to the editor`

### Task 3: The app's side: reading, and new drafts

**Files:**
- Create: `crates/codemason-app-core/src/app/workflow_drafting.rs`
- Modify: `src/app/workflow_editor.rs` (adopt a given document), `src/app/workflow_windows.rs` (a window for a given session and folder), `src/workflow_editor.rs` (`Document::draft`), `src/app/state.rs`, `src/app/event_handler.rs`, `src/app/sessions.rs` (deleting a session), `codemason-types/src/event/mod.rs` and `codemason-server/src/sse.rs` (`Event::WorkflowDeskCalled { session_id }`, not sent to clients), `codemason-gui/src/lib.rs` (`run_gui` calls `offer_workflow_drafting`)
- Test: `crates/codemason-app-core/tests/test_workflow_drafting.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `WorkflowDesk` and its types of Task 2.
- Produces:

```rust
impl Document { pub fn draft(file: WorkflowFile, workflow: &Workflow, agents: Vec<String>) -> Result<Self, ParseError>; }

/// One line in the transcript of a session, after the message `anchor`.
pub struct WorkflowCard { pub number: u64, pub name: String, pub anchor: Option<String>, pub state: CardState }
pub enum CardState { DraftOpened, DraftWaiting, DraftReplaced, DraftDiscarded, Proposed, Accepted, Refused, Ended }

impl App {
    pub fn offer_workflow_drafting(&self);
    /// `number` is that of the card; another one does nothing and returns `false`.
    pub fn open_workflow_draft(&mut self, number: u64) -> bool;
    pub fn discard_workflow_draft(&mut self, number: u64) -> bool;
    /// Bring what the card is about to the front, with the keyboard.
    pub fn show_workflow_card(&mut self, number: u64);
}
// SessionView gets `pub workflow_cards: Vec<WorkflowCard>`.
```

The desk of the app sends a request with a reply channel to the app and publishes the event; `handle_event` answers it at once. A request whose reply channel is closed is dropped without effect. File lookups, `Document::draft` and the checks run in the tool's task. The app refuses with `NotAvailable` a session that has no top-level view in it.

An open workflow belongs to a session's view when `finds_file` accepts its file from the session's folder, or when it is where `new_file` of its name would save.

A draft opens in the main tab when `main_workflow_is_empty()` and the asking session is the selected one or has the same folder. Then it raises nothing. Otherwise it waits, one per session. `open_workflow_draft` makes a window whose `Home` is the session that drafted and its folder. The name is checked again then, because a file can have come.

`Document::draft` writes the workflow with two spaces of indentation, in the order of the fields in the file format, without `layout`.

- [ ] **Step 1: Write the failing tests:**
  - `a_draft_opens_unsaved_in_an_empty_tab`: `is_unsaved`, `raise` and `asked_for` are `false`, no file exists, no run and no session was added.
  - `a_draft_leaves_an_open_workflow_alone`: with unsaved changes in the tab the text stays, no question is asked, and the card is `DraftWaiting`.
  - `a_draft_of_another_folder_waits`, although the tab is empty; its window has the folder of its session, and saving there writes to that project.
  - `a_second_draft_takes_the_place_of_the_first`: the old number opens and discards nothing.
  - `a_name_in_use_is_refused`: on disk, open in the tab, open in a window, waiting from another session.
  - `a_draft_with_an_error_is_not_shown`, an unknown agent too; one with a warning is.
  - `too_many_steps_or_bytes`: 51 steps, 256 KiB + 1.
  - `reading_sees_unsaved_text`, and not the workflow of another project.
  - `a_late_request_does_nothing`: the caller has given up before the event is handled.
  - `the_editor_does_not_answer`: with paused time, `TimedOut` after 10 seconds.
  - `a_closed_or_child_session_is_refused`.
  - `deleting_the_session_drops_its_draft`, and quitting does not ask about a waiting draft.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-app-core -E 'test(test_workflow_drafting::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-app-core -E 'test(workflow) + test(quit)'` and `cargo nextest run -p codemason-server -E 'test(sse)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): an agent's draft opens as an unsaved workflow`

### Task 4: The app's side: proposals and decisions

**Files:**
- Modify: `crates/codemason-app-core/src/app/workflow_drafting.rs`, `src/workflow_editor.rs` (the proposal in `Document`), `src/app/session_ops.rs` (`dispatch_message`), `src/app/workflow_tab.rs` and `src/app/workflow_windows.rs` (titles)
- Test: `crates/codemason-app-core/tests/test_workflow_drafting.rs`

**Interfaces:**
- Consumes: Tasks 1 to 3.
- Produces:

```rust
pub struct ProposalView { pub number: u64, pub from: String /* title of the session */, pub proposal: Proposal,
    pub preview: Preview, pub graph: Graph, pub is_on_canvas: bool, pub error: Option<String> }
impl Document { pub fn proposal(&self) -> Option<&ProposalView>; }
impl App {
    /// `Err` is the reason for a person.
    pub fn workflow_proposal_can_be_accepted(&self) -> Result<(), String>;
    pub fn accept_workflow_proposal(&mut self, number: u64) -> bool;
    pub fn refuse_workflow_proposal(&mut self, number: u64) -> bool;
    pub fn show_workflow_proposal_on_canvas(&mut self, on: bool);
}
```

Accepting: use a name that is being typed; `Proposal::apply` on the present text, with the free place that `add_step` uses if the file stores positions; check the result as `propose` did; `replace_text`. A failure sets `error`, which names the item by its number from 1, and changes nothing.

A proposal that is gone from every workflow without a decision is `Ended`. That is found in one place, by comparing the numbers that wait with those in the workflows, so that every way of leaving a document is covered. An undo after accepting stays `Accepted`.

Decisions are kept per session and put behind the text of the next `MessageOrigin::User` message that goes to the session itself, one line each, as `<workflow-editor>The person accepted your proposal for `name`.</workflow-editor>`. The bubble on screen shows only what the person typed.

Titles: the tab's notice is `proposal waiting` or `draft ready` after the notices that exist now, and only while the editor is not on screen; the title of a window ends with `(proposal waiting)`.

- [ ] **Step 1: Write the failing tests:**
  - `accepting_is_one_undo_step`: the text is that of the edits by hand; one undo restores it exactly; the file on disk is unchanged.
  - `refusing_changes_nothing`.
  - `an_edit_meanwhile_is_kept`: in another step, the proposal applies; in the same step, `error` names item 2, text and undo history stay, and after undoing the edit `Accept` works.
  - `not_during_a_dry_run_a_question_or_an_unfinished_field`: each with its reason.
  - `a_typed_name_is_used_first`.
  - `an_outdated_revision_is_refused`, also when the edit comes between the check and the adoption.
  - `a_new_error_refuses_it`, and `an_old_error_does_not`.
  - `a_newer_proposal_takes_its_place`: accepting the old number does nothing; one of another session is `OtherSession`.
  - `leaving_the_workflow_ends_it`: closing, opening another, closing its window, deleting the session; no question about it.
  - `loading_from_disk_keeps_it`.
  - `the_next_typed_message_carries_the_decisions`, once, in order, also from the queue; not an Auto-fix message, not one to a sub-agent, and not of another session. The bubble has only the typed text.
  - `titles_say_that_it_waits`.
  - `no_call_of_the_desk_saves_or_runs`: every function of the trait, with a workflow open: files, runs, text of the document and questions are as before.
- [ ] **Step 2: Run** the file as in Task 3. Expected: the new tests fail to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-app-core -E 'test(workflow) + test(quit) + test(queue)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): accept or refuse an agent's changes to a workflow`

### Task 5: The list and the preview in the pane

**Files:**
- Create: `crates/codemason-gui/src/panels/workflow_editor/proposal.rs`
- Modify: `src/panels/workflow_editor.rs` (region, commands), `src/panels/workflow_editor/keyboard.rs`, `src/panels/workflow_canvas.rs` (a label in words on a link)
- Test: `crates/codemason-gui/tests/test_workflow_proposal_gui.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `ProposalView` and the functions of Task 4.
- Produces: `pub(super) fn proposal_ui(ui, app: &App, view: &ProposalView, palette, commands: &mut Vec<Command>)`; `Command::{Accept(u64), Refuse(u64), ShowProposal(bool)}`; `pub fn effect_lines(item: &Item) -> Vec<EffectLine>` with `EffectLine { sign: char, text: String, before: Option<String>, after: Option<String> }`.

The region is between the header and the editor, also while the pane is stacked. Heading and buttons are fixed; the items scroll in at most half of the pane's height. An item of one line is a row; a command, prompt or message is in a box below it, a changed one as `Before` and `After`. The id of each button has the number of the proposal in it, and a press counts only if that button was drawn in the frame in which it began. The second click of a double click chooses nothing.

While `Show on canvas` is on, the graph shows `ProposalView::graph`, view-only and with a canvas slot of its own; cards read `new`, `changed` or `removed`, and links too. The list of steps and the settings keep showing the present workflow.

- [ ] **Step 1: Write the failing tests** (with `Rig` from `test_workflow_editor_gui.rs`):
  - `every_kind_of_change_is_in_words`: one of each `Change`; commands, prompts, messages, timeouts, roles, models and repeats are there in full; a right-to-left override is written out.
  - `effects_on_other_steps_are_listed`.
  - `accept_and_refuse_by_mouse`, `a_double_click_accepts_once`.
  - `a_press_for_the_old_list_accepts_neither`: the proposal changes between press and release, by mouse and by key.
  - `buttons_stay_in_sight`: 50 items and a prompt of 500 lines, at 900x300, 500x700 and wide; the last line can be scrolled to, by wheel and by keyboard.
  - `the_reason_is_below_accept`, for a misfit and a dry run.
  - `show_on_canvas_marks_in_words`, and turning it off brings the editor's view back.
  - `editing_goes_on_while_it_waits`.
  - `by_keyboard_only`: Tab reaches list, `Accept`, `Refuse` and `Show on canvas`; a held Enter chooses once; after the choice the step list has the focus.
  - `its_arrival_takes_no_keyboard`: while typing in the prompt, in a setting, and with a step list focused.
  - `works_in_a_workflow_window`.
  - `every_control_has_a_name`.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-gui -E 'test(test_workflow_proposal_gui::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-gui -E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(gui): the list of an agent's changes to a workflow`

### Task 6: The lines in the transcript, and the whole way

**Files:**
- Create: `crates/codemason-gui/src/panels/workflow_widget.rs`
- Modify: `src/panels/messages.rs` (`TranscriptBlock::Workflow`, its place, height and actions), the module declaration of the panels, `src/shell/windows.rs` only if a new window is not picked up as it is
- Test: `crates/codemason-gui/tests/test_workflow_widget_gui.rs`, `crates/codemason-gui/tests/test_workflow_drafting_story_gui.rs`, `tests/all.rs`

**Interfaces:**
- Consumes: `WorkflowCard`, `open_workflow_draft`, `discard_workflow_draft`, `show_workflow_card`.
- Produces: `pub fn workflow_card_ui(ui, palette, card: &WorkflowCard) -> Option<CardAction>` with `CardAction::{Show, OpenInWindow, Discard}`.

| State | Text | Buttons |
| --- | --- | --- |
| `DraftOpened` | `Drafted the workflow <name>. It is not saved.` | `Show` |
| `DraftWaiting` | `A draft of the workflow <name> is ready.` | `Open in a window`, `Discard` |
| `Proposed` | `Proposed changes to the workflow <name>.` | `Show` |
| `DraftReplaced`, `DraftDiscarded`, `Accepted`, `Refused`, `Ended` | `... replaced`, `discarded`, `accepted`, `refused`, `ended because the workflow was closed` | none |

`Show` is not there once the workflow is closed. The same card works in a session window.

- [ ] **Step 1: Write the failing tests:** `each_state_has_its_text_and_buttons`; `the_card_stays_after_its_message` when others follow; `open_in_a_window_by_mouse_and_by_keyboard`; `show_brings_the_window_or_the_tab_to_the_front`; `in_a_session_window`; `every_button_has_a_name`; and in the story file, with a real processor and a scripted model:
  - `drafts_corrects_and_saves`: the model reads the format, sends a draft with an error, gets it back, sends a good one; the person sees it, dry-runs it, saves it; the model reads it and proposes two changes; the person accepts; the next message carries the decision. Then the file holds the saved text and no run was started.
  - `a_hostile_workflow_cannot_act`: a workflow file with instructions in a prompt is read; only the marked text reaches the model, and nothing else is called.
- [ ] **Step 2: Run** `cargo nextest run -p codemason-gui -E 'test(test_workflow_widget_gui::) + test(test_workflow_drafting_story_gui::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p codemason-gui -E 'test(workflow) + test(message) + test(session_window)'`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(gui): drafts and proposals of workflows in the transcript`

### Task 7: Documentation and the checks of the whole branch

**Files:**
- Modify: `SPEC.md` (19H.8: a part `**Drafting by an agent.**` before `**Saving.**`, its last limit, and the tool list), `QUICKSTART.md`, `GUI-QUICKSTART.md`, `CHANGELOG.md`, `docs/plans/VISUALWORKFLOW.md` (phase 3: the dry run is merged, drafting is built), the status line of the spec
- Test: none new

- [ ] **Step 1: Write the documentation.** SPEC.md names who does not have the tools, that an agent which may write files can still write a workflow file with the file tools, and that a waiting draft is lost on quitting.
- [ ] **Step 2: Run the checks,** at most 4 build jobs at once and long output to a file: `cargo fmt --check`; `cargo clippy --workspace --all-targets`; the dead-code lint and `cargo doc` with `-D warnings` as in `.github/workflows/ci.yml`; `scripts/check-security-unwraps.sh`, `scripts/check-silent-errors.sh`, `scripts/check-test-env-isolation.sh`, `scripts/check-tool-rename.sh`; `python3 scripts/check-doc-links.py`; the tests of `codemason-workflow`, and those matching `workflow`, `quit`, `tool`, `permission` and `session_window` in the crates that were touched. Expected: all pass, and `git status` is clean after them.
- [ ] **Step 3: Commit** `docs: drafting of workflows by an agent`

The complete suite runs once, after the final review and the merge of `main`. The person tries it in a real window before the pull request; with a real model only if they say so.

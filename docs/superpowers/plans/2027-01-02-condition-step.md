# Condition Step Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A workflow step compares one value with a text or a number and takes the path `yes`, `no` or `uncertain`, without a model.

**Architecture:** The comparison is a pure function in `codemason-workflow`. The runner calls it in its own loop, as it stores the result of an empty For each list today: the attempt is recorded, decided and finished without a task. The editor, dry run and views get one more step type.

**Tech Stack:** Rust 2024, serde, serde_json, egui (`codemason_gui::material`), cargo nextest. No new dependency and no new `serde_json` feature.

**Spec:** `docs/superpowers/specs/2027-01-02-condition-step-design.md` (approved 2027-01-02).

## Global Constraints

- A file with a condition needs `"version": 4`. Older files stay valid and are not rewritten. The editor raises the version with the first condition and never lowers it.
- A value that cannot be compared is `uncertain`, never `yes` or `no`. An unlinked `uncertain` fails the run; an unlinked `yes` or `no` ends the path well.
- Nothing is started for a condition: no agent, command, model, permission or session. It counts neither as an agent start nor towards `limits.parallel`.
- `with` is fixed: a text or a number, no `{{`.
- The value in a reason is cut at 200 characters.
- Every `match` on `Step`, `Exit` and `StepKind` stays exhaustive.
- No `unsafe`, no production `.unwrap()`/`.expect()`, ASCII only, `///` docs, `cargo fmt` after each edit, clippy clean, Material first in the GUI.
- Tests go in `tests/`, are registered in `tests/all.rs`, write only below `target/temp/`, open no window and pass on Windows. Each is seen to fail first.
- **Existing assertions:** the owner allowed changes in four tests only, listed in Task 1. If another one fails because of this work, stop and ask.

## Review Focus

- A command writes `80` and a warning on stderr: the value is `80` (Tasks 2, 3).
- A long output is cut and the searched word was in the cut part: `uncertain`, not `no` (Task 2).
- An agent answers `Yes.` where `yes` is expected: `no`, and the reason shows the real text, so that the person sees why (Task 2).
- Conditions stand one behind the other, or the run is full with long steps: each is decided at once (Task 3).
- The person changes `Compare` from `is` with a text to `is at least`: the editor changes `with` to a number in the same undo step and never leaves a file that cannot be read (Task 5).

---

### Task 1: The file format

**Files:** create `crates/codemason-workflow/src/condition.rs`; modify `lib.rs`, `model.rs`, `validate.rs`, `edit.rs`, `dry_run.rs`, `state.rs` there, and every exhaustive `match` the compiler names in `codemason-agent`, `codemason-app-core` and `codemason-gui`. Test: `crates/codemason-workflow/tests/test_condition_format.rs`.

**Produces:**
```rust
pub const MAX_VERSION: u32 = 4;
Step::Condition { value: String, field: Option<String>, compare: Compare, with: With }   // "condition"
Exit::Yes, Exit::No                                                                      // "yes", "no"
// condition.rs
#[serde(rename_all = "snake_case")]
pub enum Compare { Is, IsNot, Contains, NotContains, MoreThan, AtLeast, LessThan, AtMost }
impl Compare {
    pub const ALL: [Self; 8];
    pub const fn words(self) -> &'static str;       // "is", "is not", "contains", "does not contain",
                                                    // "is more than", "is at least", "is less than", "is at most"
    pub const fn needs_number(self) -> bool;        // the last four
}
#[serde(untagged)]
pub enum With { Number(serde_json::Number), Text(String) }
/// `coverage.lines is at least 80`; without a field `output of test is "ok"` or `input branch is "main"`.
pub fn condition_words(value: &str, field: Option<&str>, compare: Compare, with: &With) -> String;
```
`items_reference` in `validate.rs` becomes `one_reference` and serves `value` too.

- [ ] **Step 1: The four tests the owner allowed.** Version 4 becomes 5 and `expected 1 to 3` becomes `expected 1 to 4` in `test_validate.rs` and `test_model.rs` (both `version_other_than_1_is_an_error`) and `test_foreach_format.rs` (`version_4_is_refused`, renamed `version_5_is_refused`); `MAX_VERSION` is 4 in `test_desktop_format.rs`. Nothing else in them changes.
- [ ] **Step 2: Failing tests.** `a_condition_is_read_and_written_back` (a text, `80`, `0.5` and no `field`); `an_older_file_with_a_condition_says_how_to_fix_it` (versions 1 to 3; the message holds `a condition step` and `set "version" to 4`); `the_first_condition_raises_the_version` and `deleting_it_does_not_lower_it`; `value_is_exactly_one_placeholder` (empty, text around it, two, `{{item}}`: errors); `value_follows_the_order_of_steps`; `with_has_no_placeholder`; `comparing_sizes_needs_a_number`; `contains_needs_a_text_that_is_not_empty` (also for `not_contains`; `is` with `""` is valid); `a_number_over_64_bits_is_an_error` (`18446744073709551616`); `a_field_has_no_empty_name` (`""`, `a..b`, `.a`); `an_unknown_compare_is_an_error`; `renaming_a_step_or_input_renames_it_in_value`; `a_condition_has_no_exit_done`; `an_unlinked_yes_or_no_ends_well_and_uncertain_fails`; `and_is_a_row_of_two`, `or_is_two_links_to_one_step` (through `RunState`, every combination of two answers); `a_condition_in_a_loop_is_decided_again`; `the_dry_run_asks_for_the_exit_and_counts_no_agent_and_no_place` (`parallel` 1 with an agent running: the condition is open too).
- [ ] **Step 3:** `cargo nextest run -p codemason-workflow -E 'test(test_condition_format::)'`. Expected: does not compile, no variant `Condition`.
- [ ] **Step 4: Implement.** `ends_well` is true for `Yes` and `No`. In `DryRun` a condition is among the running steps, and the check against `parallel` leaves conditions out. In the other crates give each `match` a true arm: `condition_words` where a step is described, tone `Good` for `yes` and `no`. The runner's arm is `bail!("a condition cannot run yet")`; Task 3 replaces it.
- [ ] **Step 5:** `cargo nextest run -p codemason-workflow` and `cargo check --workspace --all-targets`. Expected: all pass.
- [ ] **Step 6:** commit `feat(workflows): the file format of a Condition step`. The message names the four changed tests and the owner's word.

### Task 2: Comparing

**Files:** modify `crates/codemason-workflow/src/condition.rs`, `items.rs` (`after_header`, `inside_fence`, `item_text` and the stderr mark become `pub(crate)`), `template.rs` (the inverse of `wrap_payload` beside it). Test: `crates/codemason-workflow/tests/test_condition.rs`.

**Produces:**
```rust
pub enum ValueSource { Input, Command, Other }
pub struct Value<'a> { pub text: &'a str, pub source: ValueSource }
pub struct Decision { pub exit: Exit, pub reason: String }        // Yes, No or Uncertain
/// `hidden` is the text that stands where a secret was hidden.
pub fn decide(value: Value<'_>, field: Option<&str>, compare: Compare, with: &With, hidden: &str) -> Decision;
pub(crate) fn inside_payload(input: &str) -> Option<&str>;        // template.rs: only when the payload is all there is
```

Order of work, each able to end in `Uncertain`: take the text by source; refuse a cut one; take the field; refuse a hidden part; compare. A command's text without the `Exit code:` lines did not run to its end. Cuts are known by three notes: the line `... (N lines omitted) ...` of `Bash`, `[output cut at 4000 characters]` of a For each step, and `[payload cut at 32 KB]`.

Numbers: two whole numbers that fit `i64` or `u64` are compared as `i128`; otherwise both as `f64`. A whole number beyond that, seen as an `f64` of 2^53 or more, is `Uncertain`. So is a text comparison with a field that is an `f64`; its reason says `choose Number`.

- [ ] **Step 1: Failing tests,** each a table of `(value, field, compare, with) -> exit` and, for `Uncertain`, a part of the reason: `every_comparison_has_a_yes_and_a_no`; `text_is_trimmed_and_case_counts` (`" ok\n"` is `ok`; `OK` is not); `numbers_are_equal_in_any_form` (`80`, `80.0`, `"80"`, `8e1`); `what_is_not_a_number_is_uncertain` (`80%`, `1,200`, `0x10`, `NaN`, empty); `long_whole_numbers_are_exact` (`9007199254740993` is not `9007199254740992`); `a_whole_number_over_64_bits_is_uncertain`; `a_decimal_field_compared_as_text_is_uncertain`; `a_field_is_found_by_its_path`; `a_field_that_cannot_be_used_is_uncertain` (missing, `null`, list, object, a path through a text); `true_and_false_are_texts`; `json_may_stand_in_one_fence` (with words around it: `Uncertain`); `a_text_is_not_read_as_json_twice`; `a_command_is_its_standard_output` (with header, `[stderr]` after it, only `[stderr]`, `(no output)`); `a_command_without_an_exit_code_is_uncertain`; `an_agent_that_quotes_the_header_is_plain_text`; `a_cut_text_is_uncertain` (each note, also when `contains` would be true; a cut in `[stderr]` only does not count); `a_hidden_secret_is_uncertain` (in the compared field; in another field it does not matter); `a_payload_is_read_inside_its_mark` (and not with words around it); `the_reason_shows_what_was_compared` (`75 is not at least 80`, the value cut at 200 characters on a character boundary).
- [ ] **Step 2:** `cargo nextest run -p codemason-workflow -E 'test(test_condition::)'`. Expected: does not compile, no `decide`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `cargo nextest run -p codemason-workflow`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): compare a value with a text or a number`.

### Task 3: Running

**Files:** modify `crates/codemason-agent/src/workflow/runner.rs`, `progress.rs`. Test: `crates/codemason-agent/tests/test_workflow_condition.rs`, with the harness that `test_workflow_foreach.rs` uses.

**Produces:**
```rust
impl Progress { pub(super) fn decide(&self, step: &str) -> anyhow::Result<Decision>; }
impl Runner   { async fn decide_condition(&mut self, step: &str) -> anyhow::Result<Option<Halt>>; }
```
`Progress::decide` gives `Uncertain` when `output_view` is `Skipped` or `Empty`. The source is found as in `Progress::list`; that `match` moves into one function for both. `decide_condition` records the start, publishes `running`, stores the result with `finish_step` and returns `Halt::Lost` when the run was lost. The reason is stored as output and as reason.

- [ ] **Step 1: Failing tests.** `a_number_from_a_command_chooses_the_path` (yes, no); `errors_of_a_command_do_not_count`; `a_field_of_an_agents_reply_chooses_the_path`; `a_command_that_timed_out_is_uncertain_and_fails_the_run`; `a_linked_uncertain_goes_on`; `a_step_that_did_not_run_is_uncertain`; `three_conditions_in_a_row_are_decided`; `a_full_run_still_decides` (`parallel` 1, a long command beside it; `agent_starts` used up by an agent that runs); `it_starts_no_session_and_no_agent`; `a_later_prompt_reads_the_reason`; `a_resumed_run_keeps_the_answer`; `a_condition_left_running_is_decided_by_a_resume`; `a_lost_run_stores_no_answer`; and in `test_scheduled_workflow.rs` `a_job_chooses_by_a_field_of_the_payload`.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_workflow_condition::) + test(a_job_chooses_by_a_field_of_the_payload)'`. Expected: FAIL with `a condition cannot run yet`.
- [ ] **Step 3: Implement** in `start_steps`, after the checks of the limits and before `work`.
- [ ] **Step 4:** `cargo nextest run -p codemason-agent -E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): run a Condition step`.

### Task 4: No false warning for two answers

**Files:** modify `crates/codemason-workflow/src/validate.rs` (`check_parallel_writers`). Test: `test_condition_format.rs`.

**Produces:** `fn is_either_or(wf: &Workflow, a: &str, b: &str) -> bool`, true when a condition exists from which every path to `a` starts with one exit and every path to `b` with another. A step reachable without that condition does not count as behind it.

- [ ] **Step 1: Failing tests.** `steps_behind_yes_and_no_give_no_warning` (also two steps further on); `steps_behind_the_same_answer_give_the_warning`; `a_step_that_can_also_start_without_the_condition_gives_the_warning`; `steps_behind_a_check_keep_the_warning`; `a_step_behind_both_answers_gives_the_warning_with_a_parallel_one`.
- [ ] **Step 2:** `cargo nextest run -p codemason-workflow -E 'test(test_condition_format::)'`. Expected: the first FAILS, the others pass already; break the new rule once after Step 3 to see them fail.
- [ ] **Step 3: Implement.** Find it by removing the condition's links of one exit, or all its links, and asking whether the step can still be reached from a step without incoming links.
- [ ] **Step 4:** `cargo nextest run -p codemason-workflow`. Expected: all pass.
- [ ] **Step 5:** commit `fix(workflows): two answers of a condition never run in parallel`.

### Task 5: In the app

**Files:** modify in `crates/codemason-app-core/src/`: `workflow_editor.rs` (`StepKind::Condition`, `is_named`), `workflow_pane.rs`, `app/scheduled_workflow.rs`; in `crates/codemason-gui/src/`: `panels/workflow_editor.rs`, `panels/workflow_editor/settings.rs`, `settings/changes.rs`, `dry_run.rs`, `proposal.rs`, `panels/workflow.rs`, `dialogs/workflow_editor.rs`. Tests: `crates/codemason-app-core/tests/test_workflow_condition.rs`, `crates/codemason-gui/tests/test_workflow_condition_gui.rs`.

**Produces:**
```rust
pub const ADD_CONDITION: &str = "Add condition";     // button text "Condition", after "Check"
pub const VALUE: &str = "Value";    pub const FIELD: &str = "Field";
pub const COMPARE: &str = "Compare"; pub const WITH: &str = "With";
pub const WITH_KIND: &str = "Compare as"; pub const WITH_KINDS: [&str; 2] = ["Text", "Number"];
StepChange::{Value(String), Field(Option<String>), Compare(Compare), With(With)}
```
A new condition has an empty `value`, `is` and an empty text. `Value` uses the choices of `List`; both call one function. `StepChange::Compare` also makes `with` fit: a number from the text, or `0`; a text from the number. `Compare as` is shown only for `is` and `is not`. The card shows `condition_words` in the place of the type, cut to its width as titles are, and the details show it whole.

- [ ] **Step 1: Failing tests.** App core: `a_new_condition_says_what_is_missing`; `changing_compare_keeps_with_valid_in_one_undo_step`; `a_step_named_in_value_cannot_be_deleted_unseen` (through `is_named`); `a_finished_yes_and_no_are_no_faults`; `a_job_lists_the_comparison`. GUI: `a_condition_is_added_and_filled_in_by_keyboard`; `by_mouse_too`; `its_value_offers_the_steps_before_it_and_the_inputs`; `a_number_that_is_none_is_refused_in_the_field`; `its_three_exits_can_be_linked`; `the_dry_run_offers_yes_no_and_uncertain`; `the_live_view_shows_the_reason`; `the_start_dialog_and_a_proposal_show_the_comparison`; `a_long_comparison_stays_inside_its_card`; `every_field_has_a_name_for_a_screen_reader`.
- [ ] **Step 2:** `cargo nextest run -p codemason-app-core -p codemason-gui -E 'test(test_workflow_condition)'`. Expected: does not compile, no `ADD_CONDITION`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `cargo nextest run -p codemason-app-core -p codemason-gui -E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5:** Take a picture of the editor and the live view with the existing screenshot tests (`test_screenshots_workflows.rs`) and look at it. Run the `material-reviewer` agent and fix what it finds.
- [ ] **Step 6:** commit `feat(gui): add, change, dry run and follow a Condition step`.

### Task 6: Drafting, documents and the whole check

**Files:** modify `crates/codemason-agent/src/tool/workflow_draft.rs` (`step_schema`, `exit_schema`), `workflow/desk.rs` if its format text lists the steps; `SPEC.md` (19H, 19H.1 to 19H.3, 19H.8, new 19H.13), `QUICKSTART.md`, `GUI-QUICKSTART.md`, `CHANGELOG.md`, `docs/howtos/WORKFLOWS.md` (one example: run the tests, go on only from 80 per cent), `docs/plans/VISUALWORKFLOW.md`, the session summary. Test: `crates/codemason-agent/tests/test_workflow_desk.rs`.

- [ ] **Step 1: Failing test.** `a_drafted_condition_is_accepted_and_a_wrong_one_is_explained`: through `workflow_draft`, one valid file with a condition, and one with `at_least` and a text.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(a_drafted_condition)'`. Expected: FAIL, the schema does not offer `condition`.
- [ ] **Step 3: Implement,** then write the documents. Every JSON example in them is parsed by `cdmn workflow validate` once.
- [ ] **Step 4:** `target/temp/tests.sh` with `codemason-workflow`, `codemason-storage` and the root package added, then `target/temp/checks.sh`. Expected: no failure, every check 0.
- [ ] **Step 5:** one review of the whole branch by a fresh reviewer, with the Review Focus above. Fix Critical and Important findings, each with a test seen failing first. Run Step 4 again.
- [ ] **Step 6:** commit `docs(workflows): the Condition step`. Pushing and the pull request wait for the owner's word.

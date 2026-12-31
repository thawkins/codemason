# Team Step Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One workflow step hands its work to a team made from a blueprint, shows its leader, teammates and tasks while they work, and ends as `done` only when all of the work was done.

**Architecture:** The rules engine sees one step. The blueprint is read when the workflow is loaded, shown to the person, and stored with the run. The runner creates the team from that copy, runs the built-in `team-leader` as a foreground agent below the run's session, copies the state of the team into `workflow_step_parts` at each heartbeat, judges the result from the roster and the task list, and removes the team.

**Tech Stack:** Rust 2024, serde, rusqlite, tokio, egui (`codemason_gui::material`), cargo nextest. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-31-workflow-for-each-and-team-design.md` (approved 2026-12-31). This plan is its pull request 2. Pull request 1 is thawkins/codemason#429; this branch starts from it.

## Global Constraints

- `team` needs `"version": 2`. Its fields are `blueprint`, `context`, and optional `model` and `timeout_secs` (3600 when left out). Its exits are `done` and `failed`.
- The blueprint is read once and kept with the run. What the person was shown is what runs.
- Starting the run is consent for the blueprint's teammates and tasks. Any other tool in it runs only with an allow rule. Deny rules always hold. A run of a job never asks.
- The leader's summary is the output and never decides the exit.
- The leader does not get `team_cleanup` or `team_create`. The runner removes the team, after its parts are stored.
- The leader and every teammate count against `agent_starts`, also those added later. The leader takes one shared process place, its teammates none.
- `RunState` and the rows of `workflow_steps` do not change. Every write of a part proves the owner of the run.
- `/team`, `/swarm` and `team_create` behave as before.
- No `unsafe`, no production `.unwrap()`/`.expect()`, ASCII only, `///` docs, `cargo fmt` after each edit, clippy clean, Material first in the GUI.
- Tests go in `tests/`, are registered in `tests/all.rs`, write only below `target/temp/`, open no window and pass on Windows. Each is seen to fail first. No existing assertion is changed without the owner's word.

## Review Focus

- The leader replies while a teammate still works or waits for approval of its plan: the step must not be `done` (Task 6).
- A blueprint file that is not valid JSON, or two teammates with one name: today such a file is skipped without a word; here it is an error before the run starts (Task 2).
- The app closes or the run is cancelled in the middle: no teammate goes on working, and no team folder stays after a resume or a cancel (Task 7).
- A leader of a job starts a teammate whose prompt holds a numbered list: `team_spawn` asks and waits today, and nobody is there to answer (Task 5).
- A teammate of a workflow asks for permission while another session is open: the question can be found and answered (Task 10).

---

### Task 0: The base

- [ ] When thawkins/codemason#429 is merged, merge `main` into `claude/workflow-team`; until then work on top of it. Run `cargo check --workspace --all-targets`. Expected: no error.

### Task 1: The file format

**Files:** modify in `crates/codemason-workflow/src/`: `model.rs`, `validate.rs`, `edit.rs`, `dry_run.rs`; every exhaustive `match` on `Step` that the compiler names. Test: `crates/codemason-workflow/tests/test_team_format.rs`.

**Produces:**
```rust
Step::Team { blueprint: String, context: String, model: Option<String>, timeout_secs: Option<u64> }  // "team"
pub const MAX_TEAM_AGENTS: u32 = 9;                         // the leader and the 8 teammates of a new team
```
- [ ] **Step 1: Failing tests.** `a_team_step_is_read_and_written_back`; `a_version_1_file_with_a_team_says_how_to_fix_it` (the message holds `set "version" to 2`); `the_first_team_raises_the_version`; `a_blueprint_is_one_plain_name` (empty, `../x`, `a/b`, `a\b`, `{{inputs.x}}`: errors); `an_empty_context_is_an_error`; `context_is_a_template` (order of steps, renaming a step, `{{item}}` refused); `a_time_limit_of_0_is_an_error`; `a_team_beside_a_step_that_can_change_files_gives_the_warning`; `a_team_counts_as_one_for_parallel`; `the_dry_run_has_one_step_and_counts_up_to_9_agents`.
- [ ] **Step 2:** `cargo nextest run -p codemason-workflow -E 'test(test_team_format::)'`. Expected: does not compile, no variant `Team`.
- [ ] **Step 3: Implement.** In other crates give each `match` a true arm. The runner's arm is `bail!("a Team step cannot run yet")`; Task 6 replaces it.
- [ ] **Step 4:** the same command, then `cargo nextest run -p codemason-workflow` and `cargo check --workspace --all-targets`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): the file format of a Team step`.

### Task 2: Blueprints as data

**Files:** create `crates/codemason-agent/src/team/blueprint.rs`; modify `team/mod.rs`, `tool/team_create.rs` (its `find_blueprint_dir` moves here), `crates/codemason-app-core/src/app/blueprints.rs` (uses `list`, keeps its text functions). Test: `crates/codemason-agent/tests/test_team_blueprint.rs`.

**Produces:**
```rust
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Blueprint { pub name: String, pub found_in: String, pub readme: Option<String>,
                       pub tasks: Vec<Value>, pub spawns: Vec<Value> }     // entries as in the two files
pub struct ListedTeammate { pub name: String, pub agent: String, pub model: Option<String>, pub prompt: String }
impl Blueprint {
    pub fn teammates(&self) -> Vec<ListedTeammate>;         // entries for `team_spawn`; "general" without an agent
    pub fn other_tools(&self) -> Vec<String>;               // every tool but `team_spawn` and `team_task_create`
}
pub struct BlueprintPlace { pub name: String, pub path: PathBuf, pub scope: &'static str }  // project, config, global
pub fn list(working_dir: &Path) -> Vec<BlueprintPlace>;
pub fn find(working_dir: &Path, name: &str) -> Option<BlueprintPlace>;
pub fn searched(working_dir: &Path) -> Vec<PathBuf>;        // for "looked in ..."
pub fn read(place: &BlueprintPlace) -> Result<Blueprint, BlueprintError>;
```
`list` and `find` go through every folder above the working folder, as `team_create` does today; the list of the app stops at the nearest one and so can hide a blueprint that `team_create` finds.

- [ ] **Step 1: Failing tests.** `a_blueprint_of_a_folder_above_is_listed_and_found`; `the_nearest_of_two_wins_in_both`; `teammates_are_read_from_args_and_from_flat_keys` (`profile` as `agent_type`); `a_teammate_without_a_name_gets_the_one_team_create_gives_it`; `broken_json_is_an_error_that_names_the_file`; `an_entry_that_is_no_object_is_an_error`; `two_teammates_with_one_name_are_an_error`; `more_than_8_teammates_are_an_error`; `more_than_1_mib_is_an_error`; `other_tools_are_named`; `a_missing_file_is_an_empty_list`; `a_blueprint_survives_json`.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_team_blueprint::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.** `team_create` keeps its forgiving reading of broken files; only `read` is strict.
- [ ] **Step 4:** the same command, then `-p codemason-agent -p codemason-app-core -E 'test(blueprint) + test(team_create)'`. Expected: all pass.
- [ ] **Step 5:** commit `refactor(teams): one place that finds and reads blueprints`.

### Task 3: The run keeps its blueprints and its parts

**Files:** modify `crates/codemason-storage/src/storage.rs` (`SCHEMA_VERSION` 37 or the next free one), `storage/{workflow_runs,workflow_parts}.rs`. Test: `crates/codemason-storage/tests/test_workflow_team_parts.rs`.

**Produces:** column `workflow_runs.blueprints_json TEXT`, `NULL` in older rows; `blueprints_json: Option<String>` in `NewWorkflowRun` and `WorkflowRunRow`; and
```rust
pub struct PartState { pub number: u32, pub item: String, pub status: WorkflowPartStatus, pub exit: Option<String>,
                       pub output: Option<String>, pub reason: Option<String>, pub session_id: Option<String> }
pub fn set_workflow_parts(&self, run_id, owner, step, attempt: u32, parts: &[PartState], now_ms: i64) -> Result<bool>;
pub fn take_agent_start(&self, run_id, owner, limit: u32) -> Result<AgentStart>;  // Taken, LimitReached, NotOwner
```
`set_workflow_parts` inserts or updates by number, sets `started_ms` and `ended_ms` when a part first runs or ends, and removes no part. `take_agent_start` compares and counts in one statement.

- [ ] **Step 1: Failing tests.** `the_blueprints_of_a_run_are_kept`; `a_part_keeps_its_number_and_its_times`; `another_owner_can_write_nothing` (both functions); `the_last_agent_start_is_given_once` (two connections at the same time); `ending_a_run_ends_the_parts_of_its_team`; `a_database_of_version_36_opens_and_its_run_resumes`.
- [ ] **Step 2:** `cargo nextest run -p codemason-storage -E 'test(test_workflow_team_parts::)'`. Expected: does not compile.
- [ ] **Step 3: Implement**, repairing older databases the way version 36 did.
- [ ] **Step 4:** the same command, then `-E 'test(workflow) + test(schema)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(storage): keep the blueprints and the team of a workflow step`.

### Task 4: Loading a workflow reads its blueprints

**Files:** modify `crates/codemason-agent/src/workflow/{discovery,service,progress}.rs`, `scheduled/workflow_run.rs`. Test: `crates/codemason-agent/tests/test_workflow_team_load.rs`. `test_workflow_editor_dialogs_gui.rs` builds a `LoadedWorkflow` and gets the new field, no other change.

**Consumes:** Tasks 2 and 3. **Produces:**
```rust
LoadedWorkflow { .., pub blueprints: BTreeMap<String, Blueprint> }         // by blueprint name
pub fn unpriced_in(&self, loaded: &LoadedWorkflow) -> Vec<String>;         // WorkflowService: roles, leaders, teammates
```
`unpriced_models(&Workflow)` stays and `unpriced_in` calls it; the start dialog, `/workflow` and `cdmn workflow` move to `unpriced_in`.

- [ ] **Step 1: Failing tests.** `an_unknown_blueprint_names_where_it_looked`; `a_broken_blueprint_is_an_error_of_the_step`; `an_unknown_agent_of_a_teammate_is_an_error` (today it becomes the default agent without a word); `a_blueprint_without_teammates_gives_a_warning`; `another_tool_in_a_blueprint_gives_a_warning_that_names_it`; `more_teammates_than_agent_starts_is_an_error`; `the_run_gets_the_blueprint_that_was_loaded` (files changed between load and start, and again after the start); `a_job_reads_the_blueprints_and_agents_of_its_own_folder`; `models_of_teammates_without_a_price_are_named`; `without_a_team_no_blueprint_is_read`.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_workflow_team_load::)'`. Expected: does not compile.
- [ ] **Step 3: Implement** in the shared path of `load` and `load_file`, so the editor, the start dialog, the CLI and jobs get the same errors.
- [ ] **Step 4:** the same command, then `-E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): a run keeps the blueprints it was started with`.

### Task 5: A team from the stored blueprint

**Files:** create `crates/codemason-agent/src/workflow/team_step.rs`; modify `tool/{team_create,team_spawn,team_cleanup}.rs`, `team/{manager,leader,config}.rs`, `task/mod.rs`. Test: `crates/codemason-agent/tests/test_workflow_team_setup.rs`.

**Produces:**
```rust
TeamConfig { .., #[serde(default)] pub workflow_run: Option<String> }      // set for a team of a workflow
pub trait SpawnGate: Send + Sync { fn admit(&self) -> BoxFuture<'_, anyhow::Result<()>>; }
TeamManager { .., pub spawn_gate: Option<Arc<dyn SpawnGate>> }             // asked before each start of a teammate
pub(crate) async fn seed_from(blueprint: &Blueprint, leader: &LeaderSeed, context: &str, ctx: &ToolContext)
    -> anyhow::Result<Vec<SeedFailure>>;                                   // team_create.rs
pub(crate) struct SeedFailure { pub teammate: Option<String>, pub reason: String }
pub(crate) async fn spawn_sync_with_setup(.., allowed_tools, setup) -> anyhow::Result<TaskResult>;
    // as spawn_sync_with_allowed_tools; `setup: FnOnce(String) -> impl Future<Output = Result<()>>` is awaited
    // with the child session before the agent runs, and its error ends the task as failed
pub fn workflow_leader_task(team_name: &str, context: &str) -> String;     // leader.rs; no word about cleanup
```
- [ ] **Step 1: Failing tests.** `the_listed_teammates_start_without_a_question`; `a_deny_rule_stops_a_listed_teammate`; `a_shell_command_in_a_blueprint_needs_an_allow_rule` (without one the seeding fails and nothing of it runs; with one it runs); `tasks_are_seeded_and_assigned_to_their_teammates`; `the_context_reaches_every_teammate`; `a_list_in_a_listed_prompt_asks_nothing`; `a_leader_of_a_job_that_starts_a_teammate_with_a_list_is_refused_at_once`; `the_leader_is_not_offered_cleanup_or_create`; `team_cleanup_refuses_a_team_of_a_workflow` (says that the workflow removes it); `a_closed_gate_starts_no_teammate` (new and started again); `a_failed_setup_runs_no_agent_and_leaves_no_team`; `team_create_seeds_as_before`.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_workflow_team_setup::)'`. Expected: does not compile.
- [ ] **Step 3: Implement.** `team_create` and the workflow share one seeding function that takes entries, not a folder. Every other tool in the blueprint is checked against the rules before the first teammate starts. Teammate and task entries of a workflow skip the question but not `sets.refusal` and deny rules.
- [ ] **Step 4:** the same command, then `-E 'test(team) + test(blueprint) + test(leader)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(teams): start a team from a blueprint that a workflow keeps`.

### Task 6: The runner runs a team

**Files:** modify `workflow/{team_step,runner,steps,service}.rs`. Test: `crates/codemason-agent/tests/test_workflow_team.rs`.

**Consumes:** Tasks 3 to 5. **Produces:** `Work::Team`, and in `team_step.rs`:
```rust
pub(super) fn team_name(run_id: &str, place: usize, attempt: u32, step: &str) -> String;
    // wf-<8 of the run>-<place of the step>-<attempt>-<step>, cut at 64: the start alone is unique
#[derive(Serialize, Deserialize)] #[serde(tag = "part", rename_all = "snake_case")]
pub enum TeamPart { Leader { agent: String }, Teammate { id: String, name: String, agent: String, state: String },
                    Task { id: String, title: String, assigned_to: Option<String> } }  // JSON in `item`
pub(super) fn judge(reply: &Result<TaskResult, AgentFailure>, blueprint: &Blueprint, team: &TeamConfig,
                    tasks: &[Task]) -> Result<(), String>;                 // Err: the first thing missing
```
The order of `judge`: the leader's reply is not complete; no teammate started; `teammate "tests" of the blueprint did not start`; `teammate "tests" failed`; `teammate "tests" was still working` (any state but idle and stopped); `task 2 "Check the tests" is not completed` (cancelled and given-up ones too).

Rules the tests do not show: a part gets its number when it is first seen and keeps it. The leader's session is the session of the step. The state is read before anything is stopped, stored, and only then the team is removed: teammates stopped, manager unbound, status `Disbanded`, folder deleted, `TeamCleanedUp` published. The leader's place and its count are those of an agent step; each teammate passes the gate, which uses `take_agent_start` and the cost limit.

- [ ] **Step 1: Failing tests** (fake provider). `a_team_that_did_all_is_done_and_its_output_is_the_summary`; one each for `failed` with its reason: `a_cancelled_task`, `a_given_up_task`, `an_open_task_while_the_leader_says_all_done`, `a_teammate_that_did_not_start`, `a_failed_teammate`, `a_teammate_that_still_works`, `a_leader_without_a_complete_reply`; `a_blueprint_without_tasks_is_judged_by_its_agents`; `the_parts_follow_the_team_while_it_works`; `a_teammate_added_later_becomes_a_part_and_changes_no_number`; `the_leader_and_teammates_count_as_agent_starts`; `a_blueprint_with_more_teammates_than_starts_are_left_starts_nothing` and `a_teammate_added_at_the_limit_does_not_start` (both: run failed with `agent limit reached`); `at_the_cost_limit_no_teammate_is_added`; `a_team_with_one_shared_place_finishes`; `the_team_is_gone_after_the_run`; `the_text_of_a_task_is_kept_with_its_part`; `nine_agents_is_what_a_new_team_allows` (`MAX_TEAM_AGENTS` against `TeamSettings::default()`).
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_workflow_team::)'`. Expected: FAIL, `a Team step cannot run yet`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** the same command, then `-E 'test(workflow)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): run a Team step`.

### Task 7: Stopping, resuming and jobs

**Files:** modify `workflow/{team_step,runner,service}.rs`. Test: `crates/codemason-agent/tests/test_workflow_team_stop.rs`.

**Produces:** `pub(super) async fn remove_teams_of(processor: &Arc<SessionProcessor>, run: &WorkflowRunRow)`: stops and removes every team below the run's folder whose `workflow_run` is this run. It is called when steps are stopped, before a new attempt of a Team step, and when a run that nobody advances is cancelled or deleted. It touches no other team.

- [ ] **Step 1: Failing tests.** `a_cancel_stops_the_leader_and_every_teammate_and_removes_the_team`; the same for `the_time_limit_of_the_step`, `the_time_limit_of_the_run` and `closing_the_app`; `a_lost_run_stops_its_team_and_stores_nothing`; `a_resume_removes_the_old_team_and_starts_a_new_one` (old teammates stopped, new name, the blueprint of the start); `a_repeat_starts_a_new_team`; `cancelling_an_interrupted_run_removes_its_team`; `deleting_the_session_of_an_interrupted_run_removes_its_team`; `a_team_of_another_run_or_of_a_person_stays`; `a_teammate_of_a_job_goes_by_the_deny_rules_of_its_folder`; `a_teammate_of_a_job_is_refused_instead_of_asking`; `a_teammate_can_approve_nothing`.
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -E 'test(test_workflow_team_stop::)'`. Expected: the new ones fail.
- [ ] **Step 3: Implement.** `cancel_agents` reaches registered agents only, not teammates, so `stop_steps` calls `remove_teams_of` as well.
- [ ] **Step 4:** the same command, then `-E 'test(workflow) + test(team)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): stop, resume and remove the team of a step`.

### Task 8: What the person is told in text

**Files:** modify `workflow/{render,service,desk}.rs`, `tool/workflow_draft.rs`; `src/workflow_cli.rs`; `crates/codemason-app-core/src/app/{scheduled_workflow,slash/workflow}.rs`. Tests: `crates/codemason-agent/tests/test_workflow_render_team.rs`, `crates/codemason-app-core/tests/test_scheduled_workflow_team.rs`.

**Produces:** `pub fn steps_of(loaded: &LoadedWorkflow) -> String` in `render.rs`: the text of `steps`, and for a Team its blueprint, place and teammates. The callers that start or save something use it; `steps` stays. `RunReport::part_count` counts the tasks of a Team, or its teammates when it has no tasks; `RunReport::team_parts(step, attempt) -> Vec<(TeamPart, &WorkflowPartRow)>`, leader first, then teammates, then tasks.

- [ ] **Step 1: Failing tests.** `the_start_text_shows_the_blueprint_where_it_was_found_and_each_teammate` (CLI, dialog text and job form); `it_names_other_tools_and_says_they_need_an_allow_rule`; `text_of_a_blueprint_with_control_characters_is_shown_safely`; `status_shows_2_of_4_tasks_done_and_what_failed_or_runs`; `a_resume_says_that_the_team_begins_again` (only when a Team was interrupted); `the_format_for_agents_describes_team`; `an_agent_can_propose_a_team_step` (still saves and runs nothing).
- [ ] **Step 2:** `cargo nextest run -p codemason-agent -p codemason-app-core -E 'test(render_team) + test(scheduled_workflow_team)'`. Expected: the new ones fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** the same command, then `-E 'test(workflow)'` for both crates. Expected: all pass.
- [ ] **Step 5:** commit `feat(workflows): say what a Team step will do and has done`.

### Task 9: The editor and the run on the screen

**Files:** modify `crates/codemason-app-core/src/{workflow_editor,workflow_pane}.rs` (`StepKind::Team`); `crates/codemason-gui/src/panels/{workflow_editor,workflow,workflow_canvas}.rs`, `workflow_editor/{settings,dry_run,proposal}.rs`, `settings/changes.rs`, `workflow/items.rs`, `dialogs/workflow_editor.rs`. Test: `crates/codemason-gui/tests/test_workflow_team_gui.rs`; pictures in `test_screenshots_workflows.rs`.

- [ ] **Step 1: Failing tests.** `a_team_is_added_from_the_menu_by_keyboard` (file becomes version 2); `the_settings_offer_the_blueprints_found_with_their_place`; `an_unknown_blueprint_can_be_typed_and_shows_the_error`; `context_model_and_time_limit_are_edited_and_undone`; `the_start_dialog_shows_each_teammate_with_its_agent`; `the_dry_run_offers_done_and_failed_and_says_up_to_9`; `a_proposal_shows_all_facts_of_the_step`; `the_card_shows_2_of_4_tasks_done`; `the_step_lists_leader_teammates_and_tasks`; `leader_and_teammate_open_their_session` (mouse and keyboard); `a_task_shows_its_text_when_selected`; `resume_says_that_the_team_begins_again`.
- [ ] **Step 2:** `cargo nextest run -p codemason-gui -E 'test(test_workflow_team_gui::)'`. Expected: FAIL, no `Team` in the menu.
- [ ] **Step 3: Implement** with the fields and the list that For each uses. Blueprints are read off the drawing thread.
- [ ] **Step 4:** the same command, then `-E 'test(workflow)'`; look at the pictures, dark and light. Expected: all pass, no cut text.
- [ ] **Step 5:** run the `material-reviewer` agent, then commit `feat(gui): edit and follow a Team step`.

### Task 10: The session map and the Sessions panel

**Files:** modify `crates/codemason-app-core/src/{sessions_sidebar_state,session_map}.rs`, `app/team_event_routing.rs` where a test shows the need. Tests: `crates/codemason-app-core/tests/test_session_map_workflow_team.rs`.

- [ ] **Step 1: Failing tests.** `the_leader_is_below_the_session_that_started_the_run` (map and panel); `each_teammate_has_a_card_below_the_leader` (state, tooltip, menu); `a_teammate_that_asks_for_permission_is_marked_and_can_be_answered` (also from another session); `after_the_team_is_removed_the_leader_is_finished_and_has_no_teammates`; `after_a_resume_only_the_new_team_is_shown`; `the_leader_is_there_after_a_restart_of_the_app`; `of_finished_leaders_of_workflows_the_3_newest_stay`; `a_team_of_a_job_is_not_on_the_map`; `leaders_of_team_and_swarm_are_shown_as_before`.
- [ ] **Step 2:** `cargo nextest run -p codemason-app-core -E 'test(test_session_map_workflow_team::)'`. Expected: those that fail show what is missing; a test that passes at once stays only if it fails with its code removed.
- [ ] **Step 3: Implement.** A leader of a workflow is one whose parent is the session of a run. The leader of an interrupted attempt is left out as soon as a newer attempt of the step has started.
- [ ] **Step 4:** the same command, then `-E 'test(session_map) + test(sidebar) + test(team)'`. Expected: all pass.
- [ ] **Step 5:** commit `feat(app): show the teams of workflows with the other teams`.

### Task 11: Documents and all checks

**Files:** `SPEC.md`, `QUICKSTART.md`, `GUI-QUICKSTART.md`, `CHANGELOG.md`, `README.md` (its line about workflows), `docs/plans/VISUALWORKFLOW.md`, `docs/howtos/WORKFLOWS.md` with its pictures.

- [ ] **Step 1:** update them. `python3 scripts/check-doc-links.py`. Expected: `doc links ok`.
- [ ] **Step 2:** `cargo nextest run --workspace --no-fail-fast` in the background, output to `target/temp/team-all.txt`; `cargo clippy --workspace --all-targets`; `cargo fmt --check`; `RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports' cargo check --workspace --lib --all-features`; `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`; `cargo test --doc` for the changed crates; every `scripts/check-*.sh`. Expected: all pass.
- [ ] **Step 3:** one review of the whole branch by a fresh reviewer; fix what matters, each with a failing test first.
- [ ] **Step 4:** commit `docs(workflows): the Team step`.
- [ ] **Step 5:** the owner tries it: a team of two, one task that stays open, a cancel, the app closed in the middle and a resume, the session map. It uses a real model, so ask first. No push and no pull request before their word.

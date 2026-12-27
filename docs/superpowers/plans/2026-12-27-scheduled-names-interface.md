# Scheduled Names and Interface Implementation Plan (pull request 3 of 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One interface named "Scheduled" for every job that runs an agent on a schedule, in the app, the shell, the config, the agent's tools and over HTTP, with none of the old names left.

**Architecture:** `JobEngine` gets one list of jobs from both sources, one rule for finding a job by name, one way to start it and one way to read its history. The new command, the shell command and the dialog are thin views of that. The rest is renaming, held in place by a guard script in CI.

**Tech Stack:** Rust 2024, tokio, axum, rusqlite, clap, egui, Python 3 (guard), cargo nextest.

**Spec:** `docs/superpowers/specs/2026-12-23-scheduled-jobs-design.md` (approved 2026-12-23). Read it with this plan. This plan covers "Delivery" item 3: its sections "Names", "The interface" and "What is removed".

## Global Constraints

- Branch `claude/scheduled-rename`. Commit locally only. Do not push.
- **No alias, redirect, hint or message for an old name.** An old command, route, tool or config block behaves like any unknown one.
- The old names are those in "What is removed" of the spec. Internal Rust names go too.
- Notification targets, webhook secrets and token names exist only on config jobs. Agents' tools see app jobs only.
- Show the *name* of a secret's environment variable and whether it is set. Never its value, in any list, detail, log or error.
- `scheduled.enabled` switches off config jobs only. `scheduled.scheduler_tick_secs` (default 30) sets the engine's tick. `run_history_cap` stays (default 500).
- `SCHEMA_VERSION` stays 31. No table or stored value changes.
- `cdmn scheduled run` exits 0 on success, 1 on failure, 2 on a usage error or an unknown id.
- Words shown to a person: a **job** has **runs**. Not "event", not "service".
- Behaviour not named in this plan does not change. Ported tests keep their assertions except for names and the changes a task lists.
- Tests live in `crates/<crate>/tests/test_*.rs`, listed in that crate's `tests/all.rs`. See each new test fail first. Move files with `git mv`.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'`, never the full workspace per task.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` without warnings before each commit. Every task leaves `cargo check --workspace --all-targets` clean.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, `//!` on modules, ASCII only, no new dependency.
- Tests write only under `target/temp/`. Tests that touch env or cwd take `crate::global_env_lock()`.
- GUI from `codemason_gui::material` only.

## Details added to the spec

Reading the code for this plan settled these.

- **HTTP covers config jobs only**, as today. The spec gives both sources to the commands and the dialog, not to the routes.
- **`/scheduled` alone lists the jobs.** Today one old command lists and the other shows how to add.
- **`log` without an id shows the newest runs of all jobs**, of both sources.
- **The commands show local time**, as the dialog does. HTTP and the agent's tools keep UTC.
- **A config block remembers its file**, so a card can name the file to edit, also with `--config` or `CODEMASON_CONFIG`.
- **A config job with the id `runs` cannot be reached over HTTP**, because `GET /scheduled/runs/{id}` takes that address. The list says so. It still runs on its schedule and by hand in the app or shell.
- **`cdmn session export --no-cron` becomes `--no-scheduled`.** Import still leaves jobs out, as today.
- **The generated PDFs of the two old command pages are deleted.** No script in the repository makes new ones.

## Review Focus

1. **`/research unschedule tides` while the config has a job named `research-tides`.** The app job goes; there is no question about which one is meant. Test in Task 3.
2. **`cdmn scheduled run` of a research update.** It runs, although it is no agent turn and has no reply, and exits 0. Test in Task 4.
3. **`cdmn session import` of an archive made before this change.** The session arrives with its messages, no job is made and nothing fails. Test in Task 4.
4. **A job is deleted while its confirmation or history is open in the dialog.** The dialog says it is gone and returns to the list. Test in Task 5.
5. **`log` for a job that was deleted.** Its earlier runs are still shown. Test in Task 2.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-types/src/schedule.rs` (from `cron.rs`) | The schedule grammar |
| `crates/codemason-config/src/scheduled.rs` (from `automation.rs`) | The `scheduled` block |
| `crates/codemason-agent/src/scheduled/listing.rs` (new) | `ListedJob`: what is shown for a job, and finding one by name |
| `crates/codemason-agent/src/scheduled/mod.rs` | Listing, starting and history for both sources |
| `crates/codemason-app-core/src/app/scheduled_command.rs` (new) | `/scheduled`, taken out of `slash.rs` |
| `crates/codemason-app-core/src/app/scheduled.rs` | The `App::scheduled_*` methods |
| `crates/codemason-app-core/src/scheduled_panel.rs` (from `cron_panel.rs`) | Texts and rules of the dialog |
| `src/scheduled_cli.rs` (new) | `cdmn scheduled`, taken out of `cli.rs` |
| `crates/codemason-gui/src/dialogs/scheduled.rs` (from `cron.rs`) | The dialog |
| `crates/codemason-agent/src/tool/scheduled.rs` (from `cron.rs`) | The `scheduled_*` tools |
| `crates/codemason-server/src/routes/scheduled.rs` (from `automation.rs`) | The routes |
| `scripts/check_old_names.py`, `scripts/check-old-names.sh` (new) | The guard |

---

### Task 1: The grammar and the config block

**Files:**
- Move: `codemason-types/src/cron.rs` to `schedule.rs`; `codemason-config/src/automation.rs` to `scheduled.rs`
- Modify: both `lib.rs`, `codemason-config/src/config.rs`, `src/main.rs` (`load_startup_config`), `codemason-agent/src/scheduled/{job,mod,notify,run,app_job}.rs`, every user of the names
- Test: move `test_cron_{module,clock_change,every_no_start,from_past_every,schedule_description}.rs` to `test_schedule_*.rs`, `test_automation_config.rs` to `test_scheduled_config.rs`

**Interfaces, produced:**

| Old | New |
| --- | --- |
| `codemason_types::cron`, `CronSchedule`, `CronForm` | `codemason_types::schedule`, `Schedule`, `ScheduleForm` |
| `valid_cron_id`, `CRON_ID_MAX_LEN` | `valid_job_id`, `JOB_ID_MAX_LEN` |
| `codemason_config::automation`, `AutomationConfig` | `codemason_config::scheduled`, `ScheduledConfig` |
| `AutomationDefinition`, `AutomationTriggerKind` | `ConfigJob`, `JobTrigger` |
| field `automations` | field `jobs` |
| `Config::automation`, `automation_config()`, `automation_enabled()` | `Config::scheduled`, `scheduled_config()`, `scheduled_enabled()` |

`ScheduledConfig` also gets `#[serde(skip)] pub file: Option<PathBuf>`: the absolute path of the file the block was read from, `None` for `CODEMASON_CONFIG_CONTENT`.

- [ ] **Step 1: Write the failing tests** in `test_scheduled_config.rs`

- `the_block_is_named_scheduled_with_jobs`: `{"scheduled": {"jobs": [{"id": "a", "trigger": {"kind": "webhook"}}]}}` gives one job `a` and `scheduled_enabled()`.
- `the_old_block_is_ignored`: a config with only the old block loads without error, has `scheduled == None`, and its old name does not come back when the config is serialised.
- `a_project_cannot_set_scheduled_jobs`: through `merge_project`, the block is dropped and `"scheduled"` is in the rejected list. Port the existing assertion of `test_merge_project_privileged.rs`.
- `the_block_knows_its_file`: with `XDG_CONFIG_HOME` in a scratch folder, `Config::load()` gives `file == Some(<that folder>/codemason/codemason.json)`; with `CODEMASON_CONFIG` naming a second file that has the block, `file` is the second one; when the second file has no block, still the first.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-config -E 'test(test_scheduled_config::)'`

- [ ] **Step 3: Implement**

Rename as in the table. Set `file` in `Config::load_file` and in `load_startup_config` of `src/main.rs`. The default output folder becomes `log/scheduled` in the job's folder. The notification texts say ``Scheduled job `<id>` `` in place of the old word; their other text and every payload key stay.

- [ ] **Step 4: Run** all of `codemason-types` and `codemason-config`, and `-p codemason-agent -E 'test(/^test_scheduled/)'`. Expected: PASS.

- [ ] **Step 5: Commit** as `Name the config block of scheduled jobs "scheduled"`.

---

### Task 2: One list, one name rule, one history

**Files:**
- Create: `crates/codemason-agent/src/scheduled/listing.rs`
- Modify: `codemason-agent/src/scheduled/{mod,app_run}.rs`, `codemason-storage/src/storage/scheduled.rs`, callers of `jobs()`, `JobStatus`, `list_runs` and `list_runs_of_source`
- Test: `crates/codemason-agent/tests/test_scheduled_listing.rs`, `crates/codemason-storage/tests/test_scheduled_jobs.rs`

**Interfaces:**
- Consumes: `ConfigJob`, `ScheduledConfig::file` (Task 1).
- Produces, in `codemason_agent::scheduled` (`ListedJob` replaces `JobStatus`):

```rust
pub enum JobDefinition { App(AppJob), Config(ConfigJob) }

/// Whether the variable that holds a webhook's secret is set in this process.
pub enum WebhookSecret { NotNamed, Missing(String), Set(String) }

pub struct ListedJob {
    pub definition: JobDefinition,
    pub directory: String,
    pub next_due: Option<DateTime<Utc>>,
    pub switched_on: bool,
    pub running: bool,
    pub backend: String,
    /// `None` for a job without a webhook trigger.
    pub webhook_secret: Option<WebhookSecret>,
}

impl ListedJob {
    pub fn source(&self) -> JobSource;
    pub fn id(&self) -> &str;
    /// `app:<id>` or `config:<id>`: names this job whatever else exists.
    pub fn key(&self) -> String;
    pub fn upcoming(&self) -> Option<DateTime<Utc>>;
    /// `on`, `paused` (app) or `Off in config` (config).
    pub fn state(&self) -> &'static str;
    /// The schedule in words at `zone`, or `Runs on webhook /scheduled/<id>/webhook`.
    pub fn starts_on(&self, zone: FixedOffset) -> String;
    /// The backend when it is not `local`.
    pub fn shown_backend(&self) -> Option<&str>;
    /// The kinds, such as `slack`; empty for an app job.
    pub fn notifications(&self) -> Vec<&str>;
    pub fn warnings(&self) -> Vec<String>;
}

#[derive(thiserror::Error)]
pub enum NameError {
    #[error("no scheduled job `{0}`")]
    Unknown(String),
    #[error("two jobs are named `{0}`: use `app:{0}` or `config:{0}`")]
    Shared(String),
}

pub fn find_job<'a>(jobs: &'a [ListedJob], name: &str) -> Result<&'a ListedJob, NameError>;
/// `success`, `error`, `cancelled`, `skipped`, `suspended` or `running`.
pub fn run_state(run: &ScheduledRun) -> &'static str;

impl JobEngine {
    /// Jobs of the app by next time, then those of the config in their order.
    pub fn read_jobs(&self, storage: &Storage) -> anyhow::Result<Vec<ListedJob>>;
    pub async fn jobs(self: &Arc<Self>) -> anyhow::Result<Vec<ListedJob>>;
    /// Newest first; of all jobs without a `name`.
    pub fn read_runs(&self, storage: &Storage, name: Option<&str>, limit: usize) -> Result<Vec<ScheduledRun>, StartError>;
    pub async fn runs(self: &Arc<Self>, name: Option<&str>, limit: usize) -> Result<Vec<ScheduledRun>, StartError>;
    pub async fn run_by_name(self: &Arc<Self>, name: &str, folder: &Path) -> Result<ScheduledRun, StartError>;
    pub async fn run_by_name_to_end(self: &Arc<Self>, name: &str, folder: &Path) -> Result<FinishedRun, StartError>;
}
```

`StartError` gets `Name(#[from] NameError)`. `Storage::list_runs_of_source(source, limit)` becomes `list_recent_runs(source: Option<JobSource>, limit: usize)`.

**Rules:**
- `find_job`: a prefix `app:` or `config:` picks the source. If that finds nothing, the whole text is tried as a config id, since a config id may contain a colon. Config ids ignore case, app ids do not. A job that is off counts too.
- `run_by_name`: a config job runs in `folder` unless it has its own, an app job in its folder, also when paused. A config job that is off gives `Refused("`<id>` is off in the config")`.
- `read_runs`: a name that matches a job gives the runs of that job. A name that matches none gives the runs stored under that id, of the source its prefix names or of both. A shared name is refused.
- `warnings`, in this order when they apply:
  - ``no webhook secret: every request is refused until `webhook_secret_env` names a variable``
  - ``the webhook secret `<NAME>` is not set here``
  - ``the id `runs` cannot be reached over HTTP: choose another``

- [ ] **Step 1: Write the failing tests** in `test_scheduled_listing.rs`, on the fixture `support/scheduled_fixture.rs`

- `both_sources_are_listed_with_their_folder`: app job of folder A, config job without a folder; `source()`, `id()`, `key()`, `directory` of each.
- `a_webhook_job_shows_its_address_and_a_missing_secret`: `starts_on` is `Runs on webhook /scheduled/hook/webhook`; each of the three `WebhookSecret` values and its warning. With the variable set to `s3cret-value`, `format!("{job:?}")`, `warnings()` and `starts_on` do not contain it.
- `backend_and_notifications_are_shown`: `docker` and `["slack"]` for a config job; `None` and `[]` for a local one; an app job of a project whose stored backend is `podman` shows `podman`.
- `a_job_that_is_off_says_so`: `paused` for an app job; `Off in config` for `enabled: false` on the job and on the block, while the app job stays `on`.
- `a_shared_id_needs_its_prefix`: `find_job(.., "nightly")` is `Shared`; both prefixed forms find their job; config id `a:b` is found as `a:b`; `NIGHTLY` finds only the config job.
- `a_job_of_either_source_runs_by_name`: one run each, with the right `source` and folder; a second start is `AlreadyRunning`; a config job that is off is `Refused` and leaves no run; a paused app job runs.
- `the_history_covers_both_sources`: without a name both appear, newest first; by name only its own.
- `the_history_of_a_deleted_job_stays_readable`: after `delete_app_job`, `runs(Some("tides"), 10)` still gives its runs.
- `run_state_tells_suspended_from_running`.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_scheduled_listing::)'`

- [ ] **Step 3: Implement**

`read_jobs` holds the code of today's `jobs()` plus the app jobs; `jobs()` calls it through `storage_op`. Take the backend of an app job from `app_run::backend_label`, split so that a caller that already has the `Storage` can use it. Split `run_app_job` into its preparation and its start, so that `run_by_name_to_end` can wait for the same work. Callers that show config jobs only (the old command, `cli.rs`, the routes) filter on `source()` until their own task.

- [ ] **Step 4: Run** `-p codemason-agent -E 'test(/^test_scheduled/)'`, `-p codemason-storage -E 'test(/^test_scheduled/)'`, `-p codemason-server -E 'test(test_automation_surface::)'`, `-p codemason-app-core -E 'test(test_automation_command::) + test(test_project_delete::)'`. Expected: PASS.

- [ ] **Step 5: Commit** as `List, find and start the jobs of both sources in one place`.

---

### Task 3: The `/scheduled` command

**Files:**
- Create: `crates/codemason-app-core/src/app/scheduled_command.rs`
- Move: `cron_panel.rs` to `scheduled_panel.rs`
- Modify: `app/{slash,scheduled,state,command_place,research_schedule,research_job,research,project_delete,sessions,startup,event_handler}.rs`, `sessions_sidebar_state.rs`, `lib.rs`, `codemason-agent/src/tool/command_catalog.rs`, the GUI's calls of the renamed methods
- Test: `test_scheduled_command.rs` (from `test_automation_command.rs`), `test_scheduled_add_positional.rs` (from `test_cron_add_positional.rs`), `test_scheduled_panel.rs` (from `test_cron_panel.rs`), `test_app_jobs.rs`, `test_research_schedule.rs`, `test_project_delete.rs`

**Interfaces:**
- Consumes: everything Task 2 produces.
- Produces, on `App`. `name` is what a person types or `ListedJob::key()`:

```rust
pub fn scheduled_jobs(&self) -> Result<Vec<ListedJob>, String>;
pub fn scheduled_runs(&self, name: Option<&str>, limit: usize) -> Result<Vec<ScheduledRun>, String>;
pub fn scheduled_add(&mut self, id: &str, agent: &str, schedule: &str, prompt: &str, reset_session: bool) -> Result<String, String>;
pub fn scheduled_set_enabled(&mut self, name: &str, enabled: bool) -> Result<String, String>;
pub fn scheduled_set_reset_session(&mut self, name: &str, reset_session: bool) -> Result<String, String>;
pub fn scheduled_delete(&mut self, name: &str) -> Result<String, String>;
pub async fn scheduled_run_now(&mut self, name: &str) -> Result<String, String>;
```

Also `research_job_id`, `research_job_prompt`, `parse_research_job_prompt` for the three `research_cron_*` functions, and `sidebar.scheduled` for `sidebar.cron`.

**What the command does:**

| Form | Shows or does |
| --- | --- |
| `/scheduled`, `list` | Table: `Id`, `Source`, `Agent` (`default` when a config job names none), `Starts`, `State`, `Next due`, `Folder`, `Notes`. `Notes` holds the backend, `notifies slack`, `running`, and the warnings |
| `add [--keep-session] <name> <agent> <schedule> "<prompt>"` | As `/cron add` today |
| `remove`, `enable`, `disable <id>` | App jobs. For a config job: ``` `<id>` is set up in `<file>`: change it there ``` (`the config` when the file is `None`), changing nothing |
| `detail <id>` | Every field of the list plus prompt, session option, created and last run (app), or name, webhook secret as `` `NAME` (set) `` or `` `NAME` (not set) `` and notification kinds (config) |
| `run <id>` | `run_by_name` in the open project |
| `log [id]` | 100 newest: `Started`, `Job`, `Source`, `Trigger`, `Outcome` (`run_state`), `Backend`, `Reason` |
| `help` | These forms, the schedule forms and examples of today, and that jobs with webhooks or notifications are set up in the `scheduled` block of the config |

An empty list says: ``No scheduled jobs. Add one with `/scheduled add`. Jobs with webhooks or notifications are set up in the config.``

- [ ] **Step 1: Write the failing tests** in `test_scheduled_command.rs`

- `the_list_shows_every_fact_of_a_job`: an app job, a config webhook job without a secret, with backend `docker` and a `slack` target, and one that is off. Assert each row of the spec's table "Shown for a job".
- `a_config_job_cannot_be_changed_here`: `remove`, `enable` and `disable` name the file; the config file is byte-identical after.
- `a_shared_id_asks_for_its_prefix`: for `detail`, `run`, `log`, `remove`; with `app:` each works.
- `the_log_shows_both_sources`, `the_log_of_one_job_shows_only_its_runs`.
- `times_are_local`: a job due at a fixed instant shows it at `local_zone`, not with `+00:00`, in a zone set by `TZ` under the env lock.
- `no_secret_value_is_shown`: the variable is set to `s3cret-value`; no output of `list`, `detail`, `log` or `run` contains it.
- `the_old_commands_are_unknown`: each old command answers as `/nosuchcommand` does.
- In `test_research_schedule.rs`, `a_config_job_of_the_same_name_is_not_in_the_way`: with a config job `research-tides`, scheduling, rescheduling and unscheduling the item `tides` works and leaves the config job alone.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-app-core -E 'test(test_scheduled_command::) + test(test_research_schedule::)'`

- [ ] **Step 3: Implement**

The command calls the `App::scheduled_*` methods, so it and the dialog share each rule and each refusal. Research schedules pass `app:<id>`. Delete both old handlers, their entries in `SLASH_COMMANDS`, the completion lists, `command_place` and the catalog, and add `scheduled` to each with the sub-commands above. The two lines that Delete project keeps become one: `the run history in /scheduled log`.

- [ ] **Step 4: Port the moved tests.** Text assertions change to the new names and, for the list, the table above. Name every other changed assertion in the commit message.

- [ ] **Step 5: Run** all of `codemason-app-core`, and `-p codemason-agent -E 'test(/fr030|fr033|command_catalog/)'`. Expected: PASS.

- [ ] **Step 6: Commit** as `Manage every scheduled job with /scheduled`.

---

### Task 4: `cdmn scheduled` and the archive

**Files:**
- Create: `src/scheduled_cli.rs`
- Modify: `src/{main,cli}.rs`, `crates/codemason-agent/src/session/archive.rs`, AGENTS-LANGUAGE.md (add `src/scheduled_cli.rs` to the CLI presentation files)
- Test: `tests/test_cli_config_flag.rs`, `tests/test_scheduled_cli_command.rs` (new), `codemason-agent/tests/{test_session_archive,test_session_archive_more}.rs`, `codemason-agent/tests/inline/archive_tests.rs`

**Interfaces:**
- Consumes: `jobs`, `runs`, `run_by_name_to_end`, `ListedJob`, `run_state` (Task 2).
- Produces: `pub async fn run_cli(args: &[String], processor: Arc<SessionProcessor>, scheduled: ScheduledConfig, working_dir: PathBuf) -> Result<()>`.
- Archive: `ArchiveConfig::include_jobs`, `ImportConfig::activate_jobs`, `job_count`, `jobs_imported`, file `scheduled_jobs.json`, flag `--no-scheduled`.

Sub-commands: `list` (also with none), `run <id>`, `log [id]`, `help`, with the columns of Task 3. Changing jobs stays in the app.

- [ ] **Step 1: Write the failing tests**

In `test_scheduled_cli_command.rs`, on the scratch home and stub provider that `test_cli_config_flag.rs` uses:

- `list_shows_app_and_config_jobs`.
- `run_prints_the_reply_of_an_app_job`: exit 0, the reply on stdout.
- `run_of_a_research_update_exits_0`: the CLI engine has the research handler; its recorded detail, or `Done.` without one, is printed. If the stub cannot carry a whole update, test the printing and exit code on a `FinishedRun` with outcome `success` and no reply, and that the engine built by `run_cli` accepts a job of `RESEARCH_AGENT`.
- `run_exit_codes`: 2 without an id, for an unknown id and for a shared one; 1 for a failed run, for a job that is off and for one that is running.
- `log_shows_a_run_that_is_going`.

In `test_session_archive_more.rs`:

- `an_archive_of_an_older_version_brings_no_jobs`: an archive that holds the old job file with a correct checksum imports with `activate_jobs: true`; the messages are there, `jobs_imported == 0`, no error.

In `test_cli_config_flag.rs`, the run without a block now names an unknown job and exits 2. Add the refusal of a block with `enabled: false`, exit 1. That is the one assertion that changes.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason -E 'test(test_scheduled_cli_command::) + test(test_cli_config_flag::)'`

- [ ] **Step 3: Implement.** Register `ResearchUpdates` with the CLI's engine, as `cdmn serve` does. The engine is never started. Keep the MCP shutdown after a run and the stderr routing for machine-readable output.

- [ ] **Step 4: Run** the two files above and `-p codemason-agent -E 'test(/archive/)'`. Expected: PASS.

- [ ] **Step 5: Commit** as `Add cdmn scheduled and name the archive file scheduled_jobs.json`.

---

### Task 5: The Scheduled dialog

**Files:**
- Move: `codemason-gui/src/dialogs/cron.rs` to `scheduled.rs`
- Modify: `codemason-gui/src/{ribbon,shell}.rs`, `shell/{actions,overlays}.rs`, `platform/{menu,clipboard}.rs`, `dialogs/mod.rs`, `panels/sessions.rs`
- Test: `test_scheduled_dialog_gui.rs` (from `test_cron_dialog_gui.rs`), `test_ribbon.rs`

**Interfaces:**
- Consumes: the `App::scheduled_*` methods (Task 3), `ListedJob` (Task 2).
- Produces: `ScheduledRequest` for `CronRequest`; its ids are `ListedJob::key()`, except in `Add`. `MenuAction::Scheduled`. `SCHEDULED_TITLE = "Scheduled"`.

**What it shows:**
- The ribbon button and the title read **Scheduled**.
- Each card: id, source badge (`app` or `config`), state badge, `starts_on`, agent, next and last run, folder, prompt preview, and when they apply: backend, notification kinds, warnings in the error colour.
- **Run now** and **History** on every card. **Pause**/**Resume**, **Delete** and the session box on app jobs only.
- A config card has the line ``Set up in `<file>`. Edit it there.``
- **History** is a view inside the dialog: the 50 newest runs in a `material::table`, columns `Started`, `Trigger`, `Outcome`, `Backend`, `Reason`. **Back** and Esc return to the cards. It re-reads on the same one-second beat as the cards.
- Empty text: `No scheduled jobs`, and below it `Jobs with webhooks or notifications are set up in the config.`
- A name is taken only by an app job, so a config job's id can be used.

- [ ] **Step 1: Write the failing tests** in `test_scheduled_dialog_gui.rs`

- `a_config_card_can_be_run_and_read_but_not_changed`: `Run now` and `History` are there; `Pause run`, `Delete` and the session box are not; the file is named.
- `a_config_card_shows_its_webhook_backend_and_targets`, with the missing-secret warning; the secret's value is nowhere in the window.
- `history_lists_the_runs_of_that_job`: a finished, a skipped and a live run, with outcome and reason; Esc returns to the cards, a second Esc closes.
- `a_job_deleted_elsewhere_leaves_its_view`: delete the row in storage while its Delete question, then while its history is open. The dialog returns to the cards with ``no scheduled job `<id>` ``.
- `both_jobs_of_one_id_act_on_their_own`: `Run now` on the config card starts a config run.
- `the_empty_dialog_says_where_webhook_jobs_live`.

The ribbon button and the title now have the same accessible name. Find the dialog's nodes inside its window, not by name alone.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-gui -E 'test(test_scheduled_dialog_gui::)'`

- [ ] **Step 3: Implement.** For a deleted job, each re-read checks that the job of the open view still exists. Port every existing test of the dialog.

- [ ] **Step 4: Run** all of `codemason-gui`. Expected: PASS. Draw the dialog once with an app card, a config card and the history at 1280x800 and 640x420, light and dark, as `screenshots.rs` does, and look at the pictures.

- [ ] **Step 5: Commit** as `Show every scheduled job and its history in the Scheduled dialog`.

---

### Task 6: The agent's tools and permissions

**Files:**
- Move: `codemason-agent/src/tool/cron.rs` to `scheduled.rs`
- Modify: `codemason-agent/src/{tool/mod,session/permissions,loop_state,lib}.rs`, comments in `task/mod.rs`, `session/{mod,dispatch,loop_steps,remote_dispatch}.rs`, `team/manager.rs`, `codemason-tools-core/src/agent_complete.rs`, `codemason-app-core/src/message_text.rs`
- Test: `test_scheduled_tools.rs` (from `test_cron_tools.rs`), `test_read_only_permission_categories.rs`, `codemason-app-core/tests/{test_message_widget_more,test_tool_list}.rs`

**Interfaces, produced:** `ScheduledAddTool`, `ScheduledRemoveTool`, `ScheduledListTool`, `ScheduledEnableTool`, `ScheduledDisableTool`; tools `scheduled_add`, `scheduled_remove`, `scheduled_list`, `scheduled_enable`, `scheduled_disable`; permissions `scheduled:read` (list) and `scheduled:write` (the others).

- [ ] **Step 1: Write the failing tests** in `test_scheduled_tools.rs`

- `the_tools_have_the_new_names_and_permissions`: the five names with their category are in the default registry, and no registered name starts with the old prefix.
- `add_refuses_a_field_only_config_jobs_have`: `webhook`, `webhook_secret_env`, `notify`, `dispatch` and `backend`, one at a time; each is an error and no job is stored.
- `the_list_shows_no_config_job` (exists): also assert that remove, enable and disable of `config:<id>` answer not found.
- In `test_read_only_permission_categories.rs`: `scheduled:read` is read-only, `scheduled:write` is not.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_scheduled_tools::) + test(test_read_only_permission_categories::)'`

- [ ] **Step 3: Implement.** The descriptions and schemas say "scheduled job" where they said "event". Metadata keys and the schedule grammar text stay. A transcript with a call of an old tool uses the general summary for unknown tools; add no case for it.

- [ ] **Step 4: Run** the files above, `-p codemason-agent -E 'test(test_tool_rename_guard::)'` and the app-core files. Expected: PASS.

- [ ] **Step 5: Commit** as `Name the agent's job tools scheduled_*`.

---

### Task 7: The HTTP routes

**Files:**
- Move: `codemason-server/src/routes/automation.rs` to `scheduled.rs`
- Modify: `routes/{mod,openapi}.rs`, `crates/codemason-server/Cargo.toml` and root `Cargo.toml` (comments), `docs/openapi/codemason-client.d.ts` (regenerated)
- Test: `test_scheduled_surface.rs` (from `test_automation_surface.rs`)

**Interfaces, produced:**

| Route | Access |
| --- | --- |
| `GET /scheduled`, `GET /scheduled/runs/{id}`, `POST /scheduled/{id}/run` | Bearer token |
| `POST /scheduled/{id}/webhook` | Public, with the job's secret |

OpenAPI tag `scheduled`; schemas `ScheduledJob`, `ScheduledJobList`, `ScheduledRun`, `ScheduledRunList`, `ScheduledRunStarted`, `ScheduledWebhookRequest`. Response fields and status codes stay as they are, `200` for a started run included.

- [ ] **Step 1: Write the failing tests** in `test_scheduled_surface.rs`

- `the_old_routes_are_gone`: each of the four old routes answers `404` with a valid token and a valid secret, and starts no run.
- `only_the_webhook_is_public`: without a token the three admin routes answer `401`; the webhook with its secret answers `200`.
- `app_jobs_are_not_served`: with an app job `tides` stored, `GET /scheduled` does not list it, `POST /scheduled/tides/run` is `404` and `POST /scheduled/tides/webhook` is `401`, as for an unknown id.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-server -E 'test(test_scheduled_surface::)'`

- [ ] **Step 3: Implement**, port the other tests, and regenerate the client: `cargo run -q -- openapi --client > target/temp/client.d.ts`, look at it, then move it to `docs/openapi/codemason-client.d.ts`. Run it with `HOME` and `XDG_*` under `target/temp/`.

- [ ] **Step 4: Run** all of `codemason-server`. Expected: PASS.

- [ ] **Step 5: Commit** as `Serve scheduled jobs under /scheduled`.

---

### Task 8: The guard, the documents, and the whole branch

**Files:**
- Create: `scripts/check_old_names.py`, `scripts/check-old-names.sh`, `docs/howtos/slashcommands/scheduled.md`
- Delete: `docs/howtos/slashcommands/{cron,automation}.md` and their four files in `pdf/`
- Modify: `.github/workflows/ci.yml` (beside `check-tool-rename.sh`: `--self-test`, then the check), `SPEC.md` (16A, 19F, permissions), `QUICKSTART.md`, `GUI-QUICKSTART.md`, `README.md`, `CHANGELOG.md`, `docs/howtos/{config,permissions,research,mcp,sandbox-backends}.md`, `docs/howtos/slashcommands/{INDEX,inbox}.md`, `docs/howtos/tools/scheduling.md`, `crates/{codemason-types,codemason-server}/DOCS.md`, `docs/plans/{SCHEDULED-MANUAL-TEST,VISUALWORKFLOW}.md`

- [ ] **Step 1: Write the guard**

It reports `file:line` for every match of

```text
(?<![aA])[Cc]ron(?!tab|ym)|CRON|[Aa]utomation|AUTOMATION|/auto/
```

in the tracked `*.rs` and `Cargo.toml` files outside `vendor/`, `docs/openapi/`, `docs/howtos/`, `SPEC.md`, `QUICKSTART.md`, `GUI-QUICKSTART.md`, `README.md` and `crates/*/DOCS.md`. It skips `crates/codemason-storage/src/storage.rs` and `crates/codemason-storage/tests/test_scheduled_migration.rs`, whose upgrade steps must name what they delete, and any line with `old-name-ok: <reason>`. An empty reason fails. `--self-test` checks a hit, `crontab` and `acronym` as misses, a marker with and without a reason, as the other guards do.

- [ ] **Step 2: Run it:** `bash scripts/check-old-names.sh`. Expected: FAIL, listing what the tasks before left.

- [ ] **Step 3: Rename what it lists.** Reword ordinary English uses, such as "tests and automation" in `platform/files.rs`. Use the marker only in tests that prove an old name is gone.

- [ ] **Step 4: Write the documents**

- `scheduled.md` replaces both pages: the commands, the two places a job is defined, folders, backends, webhooks, when a job runs, history, and `cdmn scheduled`. Keep every rule the two pages hold; say each once.
- `SPEC.md`: 16A becomes "Scheduled" with grammar, commands and dialog; 19F uses the new names throughout.
- `SCHEDULED-MANUAL-TEST.md`: the new commands and block; remove the note that says to change them later.
- `CHANGELOG.md`: rewrite the unreleased entries of parts 1 and 2, so that the release describes one feature under its new name. Released sections stay. State plainly, naming the old names:
  - Old jobs, their history and their sessions are deleted. Jobs must be created again, scheduled research updates included.
  - The config block, permission rules and webhook addresses must be entered again under the new names. **A deny rule under an old name no longer protects anything.**
  - Job output goes to `log/scheduled/`. Older files stay where they are.

- [ ] **Step 5: Check the whole branch**

```bash
mkdir -p target/temp
timeout 3000 cargo nextest run --workspace --no-fail-fast > target/temp/full-tests.log 2>&1; tail -40 target/temp/full-tests.log
timeout 1500 cargo test --doc
RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports' cargo check --workspace --lib --all-features
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps
bash .claude/skills/guards/run.sh
git status --short
```

Expected: all pass, and only intended files. Run the full suite once; read the log rather than running it again.

- [ ] **Step 6: Try it for real**

With `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` under `target/temp/` and the provider variables removed, write a config with one webhook job and one `every 1m` job. Check `cdmn scheduled`, `cdmn scheduled run`, `cdmn scheduled log`, and against `cdmn serve` the four routes with `curl`. Without a provider the runs end as `error` with a reason, which is enough.

- [ ] **Step 7: Commit** as `Document scheduled jobs under one name and guard it`.

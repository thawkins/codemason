# Scheduled App Jobs Implementation Plan (pull request 2 of 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jobs created in the app run on the job engine: once per due time, in their own project, under the app and under `cdmn serve`, with a history of how each run ended.

**Architecture:** `codemason-storage` gets the table `scheduled_jobs` and a claim for it that shares the run history with config jobs. `JobEngine` reads both sources, and runs an app job in that job's own session. A `JobHandler`, registered by the app and by `cdmn serve`, runs research updates. The commands, the dialog, the agent's tools and archives then use the new table, and the cron scheduler is deleted with its data.

**Tech Stack:** Rust 2024, tokio, rusqlite, chrono, egui, cargo nextest.

**Spec:** `docs/superpowers/specs/2026-12-23-scheduled-jobs-design.md` (approved 2026-12-23). Read it with this plan. This plan covers "Delivery" item 2 only.

## Global Constraints

- Branch `claude/scheduled-jobs-cron`. Commit locally only. Do not push.
- Interface names stay as they are in this pull request: `/cron`, the `cron_*` tools, `cron:read` and `cron:write`, the Cron dialog, the `App::cron_*` methods, `cron_jobs.json`. Pull request 3 renames them. New code, tables and types use the new names.
- `SCHEMA_VERSION` goes from 30 to 31, once.
- Heartbeat 10 s, stale after 60 s, default tick 30 s, history cap `run_history_cap` (default 500, skipped runs count).
- An app job has no field for a webhook, a notification target, a token name or an execution backend. The type prevents it, not a check.
- `automation.enabled` switches off config jobs only. `scheduler_tick_secs` applies to the whole engine.
- Every write to a run names its owner token and changes nothing if the run has ended or has another owner.
- The upgrade deletes no session except those of kind `cron` and the sessions below them.
- No secret value in any list, log, error or stored row.
- Tests live in `crates/<crate>/tests/test_*.rs`, listed in that crate's `tests/all.rs`. See each new test fail first. Never weaken an existing assertion; ported tests keep theirs except where a task names the change.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'`, never the full workspace per task.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` without warnings before each commit.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, `//!` on modules, ASCII only, no new dependency.
- Tests write only under `target/temp/`. Tests that touch env or cwd take `crate::global_env_lock()`.
- Async code reaches storage only through `SessionProcessor::storage_op`.
- Do not start the built app on a real database before Task 6 is done: the old data is dropped there, under the same schema version.

## Details added to the spec

Reading the code for this plan settled these. The first one narrows a rule of the spec.

- **A paused one-shot whose time has passed cannot be resumed.** The command says to add the job again with a new time. The spec lets it run once after a restart. But a one-shot that has run is also stored as disabled, so resuming one would run it a second time.
- **A paused repeating job moves on at the next tick, without the grace.** The grace exists because another process can have a config job switched on. The switch of an app job is in the shared database. Resuming also moves a passed time on, so it never starts the job at once.
- **`scheduled_jobs` also stores `start_at`.** It holds what a clock time such as `5pm` meant when the job was created. The text is kept as typed, and reading it again tomorrow would give another day.
- **The project's backend is applied before each run.** A session copies it when it is created, so a job's session would otherwise keep an old one after `/backend`.
- **Loop state in an archive moves to the job's folder.** Runs already keep it there, but export and import use the user config folder, so an archive never contained it.

Known limit, unchanged from today: a job that comes due while the user has a chat turn running in that job's session is not held back. Only agent runs reserve a session.

## Review Focus

1. **`/research unschedule tides` in project B, while project A has scheduled its own `tides`.** B is told that A has it; A's schedule stays. Test in Task 4.
2. **A scheduled update finishes for project A while B is open.** The alert names A's folder, and its Open action never shows B's report of the same name. Test in Task 3.
3. **`/cron enable` on a one-shot that has already run.** It does not run again. Test in Task 2.
4. **The user deletes or archives the job's session.** The next run opens a new one and binds it; the job keeps working. Test in Task 2.
5. **A job is deleted while its run is going.** The run ends normally, its outcome is stored, and the job does not come back. Test in Task 2.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-types/src/scheduled.rs` | `AppJob` |
| `crates/codemason-storage/src/storage/scheduled_jobs.rs` (new) | The table's reads and writes, the claim of an app job |
| `crates/codemason-storage/src/storage.rs` | Table, version 31, session kind `scheduled`, removal of the old data |
| `crates/codemason-agent/src/scheduled/job.rs` | `Job` for both sources |
| `crates/codemason-agent/src/scheduled/app_job.rs` (new) | Creating and resuming app jobs, the rules every caller shares |
| `crates/codemason-agent/src/scheduled/app_run.rs` (new) | An app job's session, reset, prompt and loop state |
| `crates/codemason-agent/src/scheduled/handler.rs` (new) | `JobHandler` |
| `crates/codemason-agent/src/scheduled/{mod,run}.rs` | Tick, manual start and run of both kinds |
| `crates/codemason-app-core/src/app/research_job.rs` (new) | The handler for research updates |
| `crates/codemason-app-core/src/app/scheduled.rs` (new) | The `App::cron_*` methods, moved from `cron.rs` |

---

### Task 1: App jobs in storage

**Files:**
- Create: `crates/codemason-storage/src/storage/scheduled_jobs.rs`
- Modify: `crates/codemason-types/src/{scheduled,lib}.rs`, `crates/codemason-storage/src/{lib,storage}.rs`, `crates/codemason-storage/src/storage/scheduled.rs`
- Test: `crates/codemason-types/tests/test_app_job.rs`, `crates/codemason-storage/tests/test_scheduled_app_jobs.rs`

**Interfaces:**
- Consumes: `insert_run`, `live_run_exists`, `RunOwner`, `ClaimOutcome` of `storage/scheduled.rs`.
- Produces, in `codemason_types` (re-exported by `codemason_storage`):

```rust
pub struct AppJob {
    pub id: String, pub agent: String, pub prompt: String, pub directory: String,
    pub schedule: String,                    // as typed
    pub start_at: Option<DateTime<Utc>>,     // what its clock time meant at creation
    pub session_id: Option<String>, pub enabled: bool, pub stateful: bool, pub reset_session: bool,
    pub next_due: DateTime<Utc>, pub last_fired: Option<DateTime<Utc>>, pub created_at: DateTime<Utc>,
}
impl AppJob {
    /// Enabled, not stateful, restarting its session, bound to none.
    pub fn new(id: String, agent: String, prompt: String, directory: String,
               schedule: &str, now: DateTime<Utc>) -> Result<Self, ScheduleParseError>;
    /// The text parsed again, with `start_at` put back.
    pub fn parsed_schedule(&self) -> Result<CronSchedule, ScheduleParseError>;
}
```

- Produces, in `codemason_storage`:

```rust
pub struct AppJobClaim<'a> { pub run: &'a ScheduledRun, pub expected_due: DateTime<Utc>,
    pub next_due: Option<DateTime<Utc>> }    // None for a one-shot
// SessionKind::Scheduled, stored as "scheduled"
impl Storage {
    pub fn insert_app_job(&self, job: &AppJob) -> Result<bool>;             // false: the id is taken
    pub fn app_job(&self, id: &str) -> Result<Option<AppJob>>;
    pub fn list_app_jobs(&self) -> Result<Vec<AppJob>>;                     // by next_due
    pub fn list_app_jobs_of_session(&self, session_id: &str) -> Result<Vec<AppJob>>;
    pub fn delete_app_job(&self, id: &str) -> Result<bool>;
    pub fn set_app_job_enabled(&self, id: &str, enabled: bool, next_due: Option<DateTime<Utc>>) -> Result<bool>;
    pub fn set_app_job_reset_session(&self, id: &str, reset: bool) -> Result<bool>;
    pub fn set_app_job_session(&self, id: &str, session_id: &str) -> Result<bool>;
    pub fn open_app_job_session(&self, id: &str) -> Result<Option<String>>; // exists and is not archived
    pub fn pass_app_job(&self, id: &str, expected_due: DateTime<Utc>, next_due: DateTime<Utc>) -> Result<bool>;
    pub fn claim_app_job(&self, claim: &AppJobClaim<'_>, owner: RunOwner<'_>) -> Result<ClaimOutcome>;
    pub fn list_runs_of_source(&self, source: JobSource, limit: usize) -> Result<Vec<ScheduledRun>>; // newest first
    pub fn scheduled_session_ids(&self) -> Result<HashSet<String>>;         // replaces cron_session_ids in Task 4
}
```

Rules the signatures do not show:

- `set_app_job_enabled` keeps `next_due` when given `None`. `pass_app_job` changes only a **paused** job that still has `expected_due`.
- `claim_app_job` is one `Immediate` transaction, as `claim_scheduled_timer`. It returns `NotClaimed` unless the job exists, is enabled and has `expected_due`. A free one-shot becomes disabled. `last_fired` is set only on `Started`. A one-shot that is skipped stays enabled and due, and only its first skip is recorded.
- **A run of an app job blocks the next one in any folder, and also while it is suspended**, because the job has one session. So for `JobSource::App`, `live_run_exists` ignores the folder and the `suspended` flag. That applies to `start_scheduled_run` and `has_live_scheduled_run` too. The detail of a skip is `the previous run is still going`, or `the previous run is suspended`.
- `list_app_jobs` uses `lock_conn_read!`, so a tick never waits for a writer.
- `LISTED_SESSION_KINDS` gains `'scheduled'`. `cron` stays until Task 6.

- [ ] **Step 1: Write the failing tests**

`test_app_job.rs`: `a_clock_time_keeps_its_day` (`at 5pm`: `parsed_schedule().start_at` equals `next_due`, and `schedule` is `at 5pm`), `a_repeating_job_keeps_its_start`, `a_bad_schedule_is_refused`.

`test_scheduled_app_jobs.rs`, two owners `"a"` and `"b"`, fixed times:

| Test | Asserts |
| --- | --- |
| `a_job_round_trips` | Every field, for each of the three schedule forms |
| `an_id_is_taken_across_folders` | Second insert with another folder: `false`, first row unchanged |
| `a_due_job_is_claimed_once` | Two `Storage` handles on one file: `Started`, then `NotClaimed`; one run row |
| `a_claimed_one_shot_is_disabled` | `enabled` false, `last_fired` set |
| `a_paused_or_deleted_job_is_not_claimed` | `NotClaimed`, no row |
| `a_live_run_skips_the_schedule` | `Skipped`, detail as above, `next_due` moved on, `last_fired` unchanged |
| `a_suspended_run_skips_the_schedule` | `Skipped` with the suspended detail; the same for a config job is `Started` |
| `a_skipped_one_shot_stays_due` | Two claims, one skipped row, still enabled; after the run ends: `Started` |
| `a_manual_run_is_refused_while_one_is_live_or_suspended` | `start_scheduled_run` is `false` in both cases |
| `a_run_in_another_folder_holds_the_job` | `Skipped` |
| `only_a_paused_job_is_passed` | `false` for an enabled one |
| `the_runs_of_a_source_are_listed_newest_first` | Runs of two app jobs, none of a config job with the same id |
| `an_archived_session_is_not_the_jobs_session` | `open_app_job_session` is `None`, also after a delete |
| `a_scheduled_session_is_listed` | In `list_sessions_grouped` and `scheduled_session_ids` |
| `a_version_30_database_gets_the_table` | Rewound as in `test_scheduled_jobs.rs`, then an insert works |

- [ ] **Step 2: Run them to see them fail**

Run: `timeout 1500 cargo nextest run -p codemason-types -p codemason-storage -E 'test(test_app_job::) + test(test_scheduled_app_jobs::)'`
Expected: does not compile, no `AppJob`.

- [ ] **Step 3: Implement**

```sql
CREATE TABLE IF NOT EXISTS scheduled_jobs (
  id TEXT PRIMARY KEY, agent TEXT NOT NULL, prompt TEXT NOT NULL, directory TEXT NOT NULL,
  schedule TEXT NOT NULL, start_at TEXT, session_id TEXT,
  enabled INTEGER NOT NULL, stateful INTEGER NOT NULL, reset_session INTEGER NOT NULL,
  next_due TEXT NOT NULL, last_fired TEXT, created_at TEXT NOT NULL);
```

Set `SCHEMA_VERSION` to 31 and add its paragraph to the version comment.

- [ ] **Step 4: Run** the command again, then `-E 'test(scheduled) + test(migration) + test(schema_version) + test(session)'` in `codemason-storage`. Expected: PASS.

- [ ] **Step 5: Commit** as `Store the scheduled jobs of the app`.

---

### Task 2: The engine runs app jobs

**Files:**
- Create: `crates/codemason-agent/src/scheduled/{app_job,app_run}.rs`
- Modify: `crates/codemason-agent/src/scheduled/{mod,job,run,notify}.rs`
- Test: `crates/codemason-agent/tests/test_scheduled_app_engine.rs`; adapt `test_scheduled_{engine,tick}.rs` only where `Job` fields moved

**Interfaces:**
- Consumes: Task 1; `LoopState`, `inject_state_into_prompt`, `parse_tags`, `write_inbox_entries` of `loop_state.rs`; `forget_remote_sessions_for_local`; `Event::SessionHistoryReset`.
- Produces:

```rust
// scheduled/job.rs
pub struct Job { pub id: String, pub agent: Option<String>, pub prompt: String,
    pub directory: PathBuf, pub kind: JobKind }
pub enum JobKind {
    App { reset_session: bool, stateful: bool },
    Config { backend: String, notify: Vec<DispatchTarget> },
}
impl Job { pub fn source(&self) -> JobSource; pub fn from_app(job: &AppJob) -> Self; }

// scheduled/app_job.rs
pub struct NewAppJob<'a> { pub id: &'a str, pub agent: &'a str, pub schedule: &'a str,
    pub prompt: &'a str, pub folder: &'a Path, pub reset_session: bool }
pub enum AppJobError { BadId(String), NoAgent, NoPrompt, BadSchedule { text: String, reason: String },
    Taken { id: String, folder: String }, Unknown(String), TimePassed(String), Storage(anyhow::Error) }
pub fn add_app_job(storage: &Storage, new: &NewAppJob<'_>, now: DateTime<Utc>) -> Result<AppJob, AppJobError>;
pub fn set_app_job_enabled(storage: &Storage, id: &str, enabled: bool, now: DateTime<Utc>) -> Result<AppJob, AppJobError>;

// scheduled/mod.rs
impl JobEngine {
    pub async fn run_app_job(self: &Arc<Self>, id: &str) -> Result<ScheduledRun, StartError>; // manual, in the background
}
```

`add_app_job` trims its texts, checks the id with `valid_cron_id` and stores the canonical folder. The texts of `BadId`, `NoAgent`, `NoPrompt` and `BadSchedule` are those `App::cron_add` returns today. The others:

- `Taken`: ``A scheduled run named `{id}` already exists (in {folder}).``
- `Unknown`: ``No scheduled run is named `{id}`.``
- `TimePassed`: ``The time of `{id}` has passed. Add it again with a new time.``

`set_app_job_enabled` refuses a one-shot whose `next_due` is not in the future with `TimePassed`, and passes `advance_next_due(next_due, now)` for a repeating job whose time has passed.

**Tick.** After the config jobs, for each row of `list_app_jobs` with `next_due <= now`, looking at `stopped()` before each:

1. A schedule that does not parse is warned about once and ignored.
2. Paused: a repeating job gets `pass_app_job`, a one-shot is left alone.
3. Otherwise `claim_app_job`; on `Started`, run it. A storage error skips only that job until the next tick.

The early return for a config without jobs applies only when there are no app jobs either. `a_tick_without_jobs_leaves_the_database_alone` must pass unchanged. A switched-off or absent `automation` block does not stop app jobs.

**One run of an app job** follows `run.rs`, with these differences:

1. The run's `backend` is the label of its project: `execution_backend` of the project record for `project_root(folder)`, else that of the folder's config, else `local`. No backend guard is installed, and the ACP check is for config jobs only.
2. Session: `open_app_job_session`, or a new one of kind `Scheduled` in the job's folder, titled with the job id and bound with `set_app_job_session`. Then `set_session_backend` with the project's value, and `set_scheduled_run_session`.
3. `reserve_session`. A failure ends the run as `error` with its text.
4. If the session existed and `reset_session` is on, reset it while the reservation is held: `delete_messages`, `set_session_unread(false)`, `session_state_cache(..).clear()`, `forget_remote_sessions_for_local`, then publish `SessionHistoryReset`. If that fails, the run ends as `error` and no agent starts.
5. Prompt: with loop state when `stateful`. A state that cannot be read is logged and treated as empty.
6. End: after the last heartbeat that proves ownership, and before the outcome is stored, save the loop state and the inbox entries of a successful stateful run in the job's folder. A failed save is logged and does not change the outcome. No output file and no notification; `output_ref` is the session.

File work runs in `spawn_blocking`.

- [ ] **Step 1: Write the failing tests**, with the fixture of `tests/support/scheduled_fixture.rs`

| Test | Asserts |
| --- | --- |
| `two_engines_start_a_due_app_job_once` | Two processes on one database tick at once: one run |
| `an_app_job_runs_in_its_own_project` | Engine launched in B, job in A, A's config defines the agent and its model: the request used that model, the session's folder is A |
| `app_jobs_run_while_config_jobs_are_off` | Block absent, and `enabled: false`: the app job runs |
| `a_missed_time_runs_once` | Three intervals late: one run, next due in the future |
| `every_run_uses_the_same_session` | Two runs, one listed session, titled with the id |
| `a_restarting_job_starts_empty` | The second request does not hold the first prompt; `SessionHistoryReset` came before the first event of the run |
| `a_continuing_job_keeps_its_history` | The second request holds the first reply |
| `a_failed_reset_starts_no_agent` | `error`, no request sent |
| `a_deleted_or_archived_session_is_replaced` | A new session, bound to the job, `success` |
| `a_job_deleted_during_its_run_stays_deleted` | Run ends `success`; `app_job(id)` is `None` |
| `a_suspended_run_skips_the_next_time` | Skipped row with the suspended detail |
| `a_manual_run_leaves_the_schedule_alone` | `next_due`, `enabled` and `last_fired` unchanged; a second start is `AlreadyRunning` |
| `a_paused_job_moves_on_and_does_not_start_when_resumed` | No run at the tick after `set_app_job_enabled(true)` |
| `a_finished_one_shot_cannot_be_resumed` | `TimePassed`, still disabled, no run |
| `a_missing_folder_is_an_error_and_the_job_stays` | Detail names the folder; the job is still there and enabled |
| `an_unknown_agent_is_an_error` | Detail names the agent |
| `a_stateful_job_carries_its_notes` | Second prompt holds the first run's `<loop-state>`; file and inbox are in the job's folder, not in the launch folder |
| `a_run_that_was_taken_over_saves_nothing` | As the test in `test_scheduled_engine.rs`: agent cancelled, no loop-state file, no inbox entry |
| `a_job_follows_its_projects_backend` | Project set to a container entry after the first run: the stored session backend and the second run's `backend` are that entry |
| `a_stopped_owner_is_closed_and_not_repeated` | `error`, `interrupted...`; next run at the next time |
| `history_is_pruned_to_the_cap` | Cap 3, five runs: three rows |

- [ ] **Step 2: Run them to see them fail**

Run: `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_scheduled_app_engine::)'`
Expected: does not compile, no `run_app_job`.

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run** `-E 'test(scheduled) + test(loop_state)'` in `codemason-agent`. Expected: PASS.

- [ ] **Step 5: Commit** as `Run the jobs of the app on the job engine`.

---

### Task 3: Research updates run through a handler

**Files:**
- Create: `crates/codemason-agent/src/scheduled/handler.rs`, `crates/codemason-app-core/src/app/research_job.rs`
- Modify: `crates/codemason-agent/src/scheduled/{mod,run}.rs`, `crates/codemason-app-core/src/app/research_schedule.rs` (`ResearchAlert`), `crates/codemason-gui/src/panels/messages.rs` (the alert's Open action), and the matches on `StartError` in `crates/codemason-server/src/routes/automation.rs`, `crates/codemason-app-core/src/app/slash.rs` and `src/cli.rs`
- Test: `crates/codemason-agent/tests/test_scheduled_handler.rs`, `crates/codemason-app-core/tests/test_research_job.rs`, `test_research_schedule.rs`

**Interfaces:**
- Consumes: Task 2; `ScheduleDeps`, `run_scheduled_update`, `parse_research_cron_prompt`, `ItemRunClaim`.
- Produces:

```rust
// scheduled/handler.rs
/// The agent name of a research update, which only a handler can run.
pub const RESEARCH_AGENT: &str = "research";
/// The work of one run. It ends with the detail to record, or the reason it failed.
pub type HandlerRun = futures::future::BoxFuture<'static, Result<Option<String>, String>>;
pub trait JobHandler: Send + Sync {
    /// The agent name of the jobs it runs.
    fn agent(&self) -> &str;
    /// Reserves what `job` needs. Nothing is done until the future is polled,
    /// and dropping it releases everything.
    fn prepare(&self, job: &Job) -> Result<HandlerRun, String>;
}
impl JobEngine { pub fn register(&self, handler: Arc<dyn JobHandler>); }   // before `start`
// StartError gains: #[error("{0}")] Refused(String)

// app/research_job.rs
pub struct ResearchUpdates { /* Arc<SessionProcessor> */ }
impl ResearchUpdates { pub fn new(processor: Arc<SessionProcessor>) -> Self; }

// ResearchAlert gains, serde default: pub directory: Option<PathBuf>
```

Rules:

- A due `RESEARCH_AGENT` job in an engine without its handler is not claimed and not recorded. A manual start there is `Refused`.
- A manual start calls `prepare` first and answers `Refused` with its reason, so nothing is recorded. If the start is then refused as already running, the future is dropped.
- A scheduled start calls `prepare` before the claim. If that fails and the claim says `Started`, the run ends as `error` with the reason.
- The engine polls the future and sends the heartbeat. A run it has lost is dropped at once, not awaited. A panic is an `error`.
- A handler run has no session and backend `local`. Its text goes through `redact_secrets`.
- `ResearchUpdates` parses the prompt, claims the item under `<job folder>/research`, and works with `ScheduleDeps::from_processor(processor, <job folder>)`. The future owns the claim. It publishes the alert last and returns the alert's message, or `no findings changed`.
- `RESEARCH_CRON_AGENT` in `research_schedule.rs` is replaced by `RESEARCH_AGENT`.
- `StartError::Refused` maps to HTTP `409` and to exit code 1 in the shell.

- [ ] **Step 1: Write the failing tests**

`test_scheduled_handler.rs`, with a handler that waits for a gate:

| Test | Asserts |
| --- | --- |
| `a_handler_runs_its_job_instead_of_an_agent` | `success` with the returned detail, no request, no session |
| `an_engine_without_the_handler_leaves_the_job` | No row, still due; a second engine with the handler then runs it |
| `a_refused_manual_start_records_nothing` | `Refused` with the reason, no row |
| `a_busy_item_fails_the_scheduled_run` | `error` with the reason, `next_due` moved on |
| `a_failing_or_panicking_handler_is_an_error` | Detail set; the job runs again at its next time |
| `a_lost_handler_run_is_dropped` | After another owner interrupts it: the future was dropped, the row still says `interrupted...` |

`test_research_job.rs`: `an_update_claims_its_item` (a second `prepare` fails with today's text while the first future lives, and works after it is dropped), `an_update_works_in_the_folder_of_its_job` (cwd is another project), `a_prompt_that_is_no_update_is_refused`.

`test_research_schedule.rs`: `an_alert_of_another_project_names_its_folder` (`message()` ends with ` (in <folder>)` when the folder is not the open one, and Open is not offered), and `test_notice_of_an_older_version_still_decodes` unchanged.

- [ ] **Step 2: Run them to see them fail**, with `-E 'test(test_scheduled_handler::)'` in `codemason-agent` and `-E 'test(test_research_job::) + test(test_research_schedule::)'` in `codemason-app-core`.

- [ ] **Step 3: Implement.** `message()` takes the open folder: `pub fn message(&self, open: &Path) -> String`. The recorded detail passes the job's own folder, so it names none.

- [ ] **Step 4: Run** the same commands, and `-E 'test(research)'` in `codemason-gui`. Expected: PASS.

- [ ] **Step 5: Commit** as `Run scheduled research updates on the job engine`.

---

### Task 4: The app, the tools and the server use app jobs

**Files:**
- Create: `crates/codemason-app-core/src/app/scheduled.rs`
- Modify: `crates/codemason-app-core/src/app/{state,init,startup,quit,slash,research_schedule,late_results}.rs`, `crates/codemason-app-core/src/{cron_panel,sessions_sidebar_state}.rs`, `crates/codemason-gui/src/dialogs/cron.rs`, `crates/codemason-agent/src/tool/cron.rs`, `src/main.rs`
- Delete: `crates/codemason-app-core/src/app/cron.rs` with `tests/inline/cron_tests.rs`, `crates/codemason-tools-core/src/cron_log.rs` with `tests/inline/cron_log_tests.rs`
- Test: `test_cron_add_positional.rs`, `test_cron_panel.rs`, `test_research_schedule.rs`, `test_startup_services.rs`, `test_session_menu.rs`, `test_slash_deep2.rs`, `test_cron_tools.rs`, `test_cron_dialog_gui.rs`, `test_research_menu_gui.rs`; new `crates/codemason-app-core/tests/test_app_jobs.rs`, which takes over what remains of `test_cron_scheduler_run.rs`

**Interfaces:**
- Consumes: Tasks 1 to 3.
- Produces: the `App::cron_*` methods keep their names, arguments and texts; `cron_events` returns `Vec<AppJob>`. The functions of `cron_panel` take `&AppJob`.

What changes in each place:

| Place | Change |
| --- | --- |
| `/cron add`, dialog, `App::cron_add` | `add_app_job` with `app.cwd_path` |
| `cron_add` tool | `add_app_job` with `ctx.working_dir`; the schema stays, with `additionalProperties: false` |
| Enable and disable, all three | `set_app_job_enabled` |
| Run now | `job_engine.run_app_job`. An agent the job's folder does not have is refused first, with today's text. The answer names the run instead of the task |
| `/cron log [id]` | The newest 100 runs of app jobs: started, id, trigger, outcome or `running`, reason; cells through `mdtable::cell` |
| `/cron detail` | One new row, `Folder` |
| `/research schedule` | Refused when the schedule belongs to another folder: ``research/<name> is already scheduled by <folder>`` |
| `/research unschedule` | Refused in the same way. `research_schedules()` lists only those of the open project |
| Research card in the dialog | `Open report` only for a job of the open project |
| `late_results.rs`, sidebar clock | `SessionKind::Scheduled`, `scheduled_session_ids` |
| `init.rs`, `run_serve` in `main.rs` | `job_engine.register(Arc::new(ResearchUpdates::new(..)))` before `start` |
| `state.rs`, `startup.rs`, `quit.rs` | `cron_scheduler` and its start and stop are removed |

Folders are compared in canonical form.

- [ ] **Step 1: Write or port the tests**

New in `test_app_jobs.rs`: `a_job_keeps_the_folder_it_was_added_in` (add in A, focus B, `Run now`: session folder is A), `run_now_answers_before_the_run_ends`, `run_now_refuses_a_running_job`, `the_log_shows_how_runs_ended` (one `error` with its reason, one `running`), `a_reset_empties_the_open_view`, `a_job_session_appears_once_with_a_clock`.

New in `test_research_schedule.rs`: `a_schedule_of_another_project_is_not_replaced`, `a_schedule_of_another_project_is_not_removed` (both: the other row is unchanged and the message names its folder), `only_schedules_of_the_open_project_are_listed`.

New in `test_cron_tools.rs`: `a_webhook_or_notification_field_is_refused`, `a_tool_job_runs_in_the_folder_of_its_session`, `the_list_shows_no_config_job`.

New in `tests/test_cli_config_flag.rs`: `serve_runs_an_app_job` (scratch `HOME`, a due job stored before the start, no provider: a run is recorded, for a folder other than the server's).

Port the rest: rows are built as `AppJob`, and `schedule_raw` becomes `schedule`. The only assertions that change are the texts `Taken` and the task id in Run now. These tests are dropped, and the pull request names what replaces them:

| Dropped | Replaced by |
| --- | --- |
| `inline/cron_tests.rs`, `test_cron_scheduler_run.rs` | The tests of Tasks 2 and 3 with the same scenario |
| `inline/cron_log_tests.rs` | `the_log_shows_how_runs_ended` and the history tests of Task 1 |
| `test_startup_services_start_the_cron_scheduler` | `the_engine_starts_with_the_app` |

Before deleting a file, go through its tests one by one and name the test that covers each. Port any without one.

- [ ] **Step 2: Run the new tests to see them fail**, with `-E 'test(test_app_jobs::) + test(test_research_schedule::)'` in `codemason-app-core`.

- [ ] **Step 3: Implement**, then delete the old files.

- [ ] **Step 4: Run** `-E 'test(cron) + test(scheduled) + test(research) + test(app_jobs) + test(startup_services) + test(session_menu) + test(slash)'` in `codemason-app-core`, `-E 'test(cron) + test(research_menu) + test(sessions)'` in `codemason-gui`, `-E 'test(cron)'` in `codemason-agent`, all of `codemason-tools-core`, and `-E 'test(cli_config_flag)'` in `codemason`. Then `cargo clippy --workspace --all-targets`.

Expected: PASS, no warnings.

- [ ] **Step 5: Commit** as `Move the jobs of the app from the cron scheduler to the engine`.

---

### Task 5: Archives carry app jobs

**Files:**
- Modify: `crates/codemason-agent/src/session/archive.rs`
- Test: `crates/codemason-agent/tests/test_session_archive.rs`, `test_session_archive_more.rs`

**Interfaces:**
- Consumes: `list_app_jobs_of_session`, `insert_app_job`, `set_app_job_session`, `delete_app_job`, `loop_state.rs`.
- Produces: nothing new. The file stays `cron_jobs.json`, with the fields it has now, until pull request 3.

Rules:

- An imported job gets the new session's folder, a new id as today, and that session as its own.
- A session that brings jobs is created with kind `Scheduled`, so that it has a clock and its jobs may reset it. Without jobs it stays `Interactive`.
- Loop state is read from `<job folder>/loop-state/` and restored to `<new session's folder>/loop-state/`. Only regular files are read, as today. If the folder does not exist or cannot be written, the import fails with nothing stored.
- An import that fails removes its jobs and its session, as today.

- [ ] **Step 1: Write the failing tests:** `an_imported_job_runs_in_the_new_sessions_folder`, `a_session_with_jobs_is_imported_as_scheduled`, `loop_state_travels_between_job_folders` (export from A, import into B: the file is in B under the new id, and the user config folder has none). In `import_rekeys_loop_state_to_the_imported_cron_job` and the round-trip test, only the place where the file is looked for changes.

- [ ] **Step 2: Run them to see them fail:** `timeout 1500 cargo nextest run -p codemason-agent -E 'test(session_archive)'`

- [ ] **Step 3: Implement**, and remove `codemason_data_dir` once nothing calls it.

- [ ] **Step 4: Run** the command again. Expected: PASS.

- [ ] **Step 5: Commit** as `Export and import scheduled jobs with their folder`.

---

### Task 6: Remove the old data, and document

**Files:**
- Modify: `crates/codemason-storage/src/{lib,storage}.rs`, `crates/codemason-types/src/{cron,lib}.rs`, `SPEC.md` (16A, 19F), `QUICKSTART.md`, `GUI-QUICKSTART.md`, `README.md`, `CHANGELOG.md`, `docs/howtos/slashcommands/{cron,inbox,automation}.md`, `docs/howtos/{research,permissions}.md`, `docs/howtos/tools/scheduling.md`, `crates/{codemason-types,codemason-agent,codemason-tools-core}/DOCS.md`
- Delete: `test_cron_storage_round_trip.rs`, `test_cron_events_table.rs`, `test_cron_lifecycle.rs`, `test_cron_reset_session_migration.rs`; the `CronEvent` tests in `codemason-types`
- Test: `crates/codemason-storage/tests/test_scheduled_migration.rs`

**Interfaces:**
- Produces: `remove_old_automation_data` becomes `remove_old_scheduler_data(tx: &Connection) -> Result<()>`, for the session kinds `automation` and `cron` and the tables `automation_runs` and `cron_events`.

- [ ] **Step 1: Write the failing test** `the_upgrade_removes_cron_jobs_and_their_sessions`

A file database rewound to version 30 with two `cron_events` rows and these sessions: `job` (kind `cron`, with messages), its sub-agent `job-child`, an archived `cron` session, an interactive session **titled like the job**, a `scheduled_run` session and a `workflow` session. After reopening:

- `cron_events` does not exist and `scheduled_jobs` is empty.
- `job`, `job-child` and the archived one are gone with their messages and search entries, and `session_presence` reports them as `Deleted`.
- The other three remain with their messages, and searching still finds them.
- Reopening again changes nothing.

In the existing test for version 28, the `cron` session now goes too. That is the one assertion that changes there. `two_processes_can_upgrade_at_once` stays as it is.

- [ ] **Step 2: Run it to see it fail:** `timeout 1500 cargo nextest run -p codemason-storage -E 'test(test_scheduled_migration::)'`

- [ ] **Step 3: Implement**

Remove `cron_events` from `SCHEMA_DDL`, its three entries in `add_task_columns` (they would alter a table that a new database does not have), every `*_cron_event*` and `cron_session*` method, `CronEventRow`, `SessionKind::Cron` and `CronEvent`. Keep the schedule grammar, `CronSchedule`, `CronForm` and `valid_cron_id`. Before deleting a storage test, name the test of Task 1 that covers it, and port any without one.

- [ ] **Step 4: Run** all of `codemason-storage` and `codemason-types`. Expected: PASS.

- [ ] **Step 5: Update the documents**

- `SPEC.md`: 16A keeps the grammar, commands and dialog; its scheduler, logging and guard sections point to 19F. 19F covers app jobs: the table, folder, session, overlap when suspended, handler, pausing, and `cdmn serve`.
- Command and how-to pages: jobs run in the project they were made in, also under `cdmn serve` with no window open; pause a job to stop it; what `/cron log` shows; a passed one-shot must be added again.
- `CHANGELOG.md`, stated plainly: **old scheduled jobs, their history and their sessions are deleted at the first start, scheduled research updates included, and must be created again.** Close every running Codemason first. Log and loop-state files stay on disk, and `log/cron-*.jsonl` is no longer written.

- [ ] **Step 6: Check the whole branch**

```bash
mkdir -p target/temp
timeout 3000 cargo nextest run --workspace --no-fail-fast > target/temp/full-tests.log 2>&1; tail -40 target/temp/full-tests.log
timeout 1500 cargo test --doc
RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports' cargo check --workspace --lib --all-features
cargo clippy --workspace --all-targets -- -D warnings -A clippy::used_underscore_items -A clippy::redundant_pub_crate -A clippy::wildcard_imports
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps
cargo fmt --check
for s in scripts/check-*.sh; do "$s" || echo "FAILED $s"; done
python3 scripts/check-doc-links.py
grep -rnE 'cron_events|CronEvent|SessionKind::Cron|cron_log|cron_scheduler' crates src --include='*.rs'
git status --short
```

Expected: all pass. The `grep` finds only the upgrade step, its version comments, its test, and `App::cron_events`. The last command shows only intended files. Run the full suite once; read the log rather than running it again.

- [ ] **Step 7: Try it for real**

Build the debug binary. With `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` under `target/temp/` and the provider variables removed, make two project folders A and B. Import an archive that holds one `every 1m` job into A. Run `cdmn serve` in A and in B on two ports for three minutes. `scheduled_runs` must hold one run a minute, not two, each with folder A. Without a provider the runs end as `error` with a reason, which is enough for this check.

- [ ] **Step 8: Commit** as `Remove the cron scheduler's data and document app jobs`.

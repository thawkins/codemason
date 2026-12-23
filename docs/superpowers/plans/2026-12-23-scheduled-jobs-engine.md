# Scheduled Jobs Engine Implementation Plan (pull request 1 of 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jobs defined in the user config run on one engine that starts each due time once, remembers it across restarts and records how every run ended.

**Architecture:** `codemason-storage` owns the timers, the run history and the claim, which is one write transaction. `codemason-agent::scheduled` holds `JobEngine`: it ticks, claims, starts an agent through `AgentManager`, watches it and finishes the run. The app, `cdmn serve`, `/webapi`, the HTTP routes and the CLI all call that engine; `AutomationService` is deleted.

**Tech Stack:** Rust 2024, tokio, rusqlite, chrono, axum, cargo nextest.

**Spec:** `docs/superpowers/specs/2026-12-23-scheduled-jobs-design.md` (approved 2026-12-23). Read it with this plan. This plan covers "Delivery" item 1 only.

## Global Constraints

- Branch `claude/one-scheduler-design`. Commit locally only. Do not push.
- Interface names stay as they are in this pull request: `/automation`, `cdmn automation`, the `automation` config block, the HTTP paths. Pull request 3 renames them. New code, tables and types use the new names.
- The cron scheduler, its tables and its tools are not touched. Pull request 2 replaces them.
- `SCHEMA_VERSION` goes from 28 to 29, once.
- Heartbeat 10 s, stale after 60 s, default tick 30 s, history cap `run_history_cap` (default 500).
- Overlap: a schedule is skipped and a manual start refused while a scheduled or manual run of the same job and folder is live. A webhook always starts.
- Every write to a run names its owner token and changes nothing if the run has ended or has another owner.
- No secret value in any list, log, error or stored row.
- Tests live in `crates/<crate>/tests/test_*.rs`, listed in that crate's `tests/all.rs`. See each new test fail first. Never weaken an existing assertion; ported tests keep theirs except where a task names the change.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'`, never the full workspace per task.
- `cargo fmt` after every `.rs` edit; `cargo clippy -p <crate> --all-targets` without warnings before each commit.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, `///` on public items, `//!` on modules, ASCII only, no new dependency.
- Tests write only under `target/temp/`. Tests that touch env or cwd take `crate::global_env_lock()`.
- Async code reaches storage only through `SessionProcessor::storage_op`.
- Do not start the built app on a real database before Task 6 is done: the old data is dropped there, under the same schema version.

## Details added to the spec

Reading the code for this plan settled these. None changes agreed behaviour.

- **An engine writes a timer only when its own schedule text changes.** `cdmn serve` keeps its start-up config while the app reads the new one. If both wrote on every tick, they would reset each other's timer forever and the job would never run. An engine whose text differs from the stored one leaves the job alone and logs that once.
- **A run ends when the agent's session is released, not when its task looks finished.** A force-killed task reads `Failed` while its agent may still be running. Removing the backend setting then would send its next command to the host.
- **The app always starts the engine**, because a config change must apply at the next tick. With the service off or unconfigured it starts no run.
- A paused one-shot whose time passes becomes `done`.
- A run's record calls the job `job_id`, also in HTTP answers and the generic webhook notification, where it was `automation_id`.
- `RunOutcome` gains `Skipped`.

## Review Focus

1. **The user edits a job's schedule while `cdmn serve` still runs with the old config.** The new schedule runs on time; the two do not reset each other. Test in Task 4.
2. **`"directory": "~/Projects/site"`.** It means the home folder, as in a shell. Test in Task 3.
3. **The agent of a container job is force-killed but still running.** Its later commands never reach the host. Test in Task 3.
4. **Two jobs share an id, or differ only in upper and lower case.** The first one is used, the other never runs, and the log says so once. Test in Task 4.
5. **A schedule has a typing mistake.** That job never runs and shows no next time; other jobs still run, and the log is not filled on every tick. Test in Task 4.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-types/src/scheduled.rs` (new) | `ScheduledRun`, `JobSource`, `RunTrigger`, `RunOutcome` |
| `crates/codemason-storage/src/storage/scheduled.rs` (new) | Timers, runs, the claim |
| `crates/codemason-storage/src/storage.rs` | Tables, version 29, removal of the old data |
| `crates/codemason-agent/src/task/mod.rs` | `spawn_in_session` uses the job folder's config; the cut-off test |
| `crates/codemason-agent/src/scheduled/mod.rs` (new) | `JobEngine`: public calls and the tick loop |
| `crates/codemason-agent/src/scheduled/job.rs` (new) | `Job`, `ConfigSource`, folder rules |
| `crates/codemason-agent/src/scheduled/run.rs` (new) | Starts, watches and finishes one run |
| `crates/codemason-agent/src/scheduled/backend.rs` (new) | Per-session backend setting, moved from `automation/mod.rs` |
| `crates/codemason-agent/src/scheduled/notify.rs` (moved) | From `automation/dispatch.rs` |
| `crates/codemason-config/src/automation.rs` | The optional `directory` of a job |

---

### Task 1: Timers, runs and the claim in storage

**Files:**
- Create: `crates/codemason-types/src/scheduled.rs`, `crates/codemason-storage/src/storage/scheduled.rs`
- Modify: `crates/codemason-types/src/lib.rs`, `crates/codemason-types/src/automation.rs`, `crates/codemason-storage/src/lib.rs`, `crates/codemason-storage/src/storage.rs` (`SCHEMA_VERSION`, `SCHEMA_DDL`, `mod scheduled;` beside `mod workflow_runs;`)
- Test: `crates/codemason-types/tests/test_scheduled_run.rs`, `crates/codemason-storage/tests/test_scheduled_jobs.rs`

**Interfaces:**
- Consumes: `lock_conn!`, `lock_conn_read!`, and the owner and heartbeat pattern of `storage/workflow_runs.rs`.
- Produces, in `codemason_types` (re-exported by `codemason_storage`):

```rust
pub enum JobSource { App, Config }                       // "app", "config"
pub enum RunTrigger { Webhook, Schedule, Manual }        // "webhook", "schedule", "manual"
pub enum RunOutcome { Success, Error, Cancelled, Skipped } // moved here, "skipped" added
pub struct ScheduledRun {
    pub id: String, pub source: JobSource, pub job_id: String, pub directory: String,
    pub trigger: RunTrigger, pub started_at: DateTime<Utc>, pub ended_at: Option<DateTime<Utc>>,
    pub outcome: Option<RunOutcome>, pub backend: String, pub output_ref: Option<String>,
    pub session_id: Option<String>, pub detail: Option<String>, pub suspended: bool,
}
impl ScheduledRun {
    pub fn start(id: String, source: JobSource, job_id: String, directory: String,
                 trigger: RunTrigger, backend: String) -> Self;
}
```

The three enums have `as_str`, `from_label`, `Display` and snake_case serde, as `AutomationTrigger` does. Unknown labels read as `Config`, `Manual` and `Error`. `automation.rs` re-exports `RunOutcome` from here until Task 6.

- Produces, in `codemason_storage`:

```rust
pub struct ScheduledTimer { pub id: String, pub directory: String, pub schedule: String,
    pub next_due: DateTime<Utc>, pub done: bool, pub last_fired: Option<DateTime<Utc>> }
pub struct RunOwner<'a> { pub token: &'a str, pub now_ms: i64, pub stale_before_ms: i64 }
pub struct TimerClaim<'a> { pub run: &'a ScheduledRun, pub timer_directory: &'a str,
    pub schedule: &'a str, pub expected_due: DateTime<Utc>,
    pub next_due: Option<DateTime<Utc>> }                // None for a one-shot
pub enum ClaimOutcome { Started, Skipped, NotClaimed }

impl Storage {
    pub fn set_scheduled_timer(&self, id: &str, directory: &str, schedule: &str, next_due: DateTime<Utc>) -> Result<()>;
    pub fn scheduled_timer(&self, id: &str, directory: &str) -> Result<Option<ScheduledTimer>>;
    pub fn claim_scheduled_timer(&self, claim: &TimerClaim<'_>, owner: RunOwner<'_>) -> Result<ClaimOutcome>;
    pub fn pass_scheduled_timer(&self, id: &str, directory: &str, expected_due: DateTime<Utc>, next_due: Option<DateTime<Utc>>) -> Result<bool>;
    pub fn start_scheduled_run(&self, run: &ScheduledRun, owner: RunOwner<'_>) -> Result<bool>;
    pub fn heartbeat_scheduled_run(&self, id: &str, token: &str, now_ms: i64, suspended: bool) -> Result<bool>;
    pub fn set_scheduled_run_session(&self, id: &str, token: &str, session_id: &str) -> Result<bool>;
    pub fn finish_scheduled_run(&self, id: &str, token: &str, outcome: RunOutcome, detail: Option<&str>, output_ref: Option<&str>) -> Result<bool>;
    pub fn interrupt_stale_scheduled_runs(&self, owner: RunOwner<'_>) -> Result<usize>;
    pub fn has_live_scheduled_run(&self, source: JobSource, job_id: &str, directory: &str, owner: RunOwner<'_>) -> Result<bool>;
    pub fn list_scheduled_runs(&self, source: JobSource, job_id: &str, limit: usize) -> Result<Vec<ScheduledRun>>;
    pub fn get_scheduled_run(&self, id: &str) -> Result<Option<ScheduledRun>>;
    pub fn prune_scheduled_runs(&self, source: JobSource, job_id: &str, keep: usize) -> Result<usize>;
}
```

Rules the signatures do not show:

- `set_scheduled_timer` inserts, or replaces schedule and due time and clears `done` **only if the stored text differs** (one `INSERT ... ON CONFLICT DO UPDATE ... WHERE schedule <> excluded.schedule`).
- **Live** means: same source, job id and run folder; `ended_at IS NULL`; not suspended; trigger `schedule` or `manual`; and owned by `token` or with `heartbeat_ms >= stale_before_ms`. An engine's own run is live however old its heartbeat is.
- `claim_scheduled_timer` uses `TransactionBehavior::Immediate`. It returns `NotClaimed` unless `next_due`, `schedule` and `done = 0` match. If a run is live, it records a `skipped` run, already ended, with detail `the previous run is still going`, and moves a repeating timer on. A one-shot (`next_due: None`) then keeps its due time, and only its first skip is recorded: none is added if this job has a skipped run started at or after `expected_due`. Otherwise it inserts the run and moves the timer on, or sets `done`, and sets `last_fired`.
- `pass_scheduled_timer` moves a due time on without a run; `None` sets `done`.
- `start_scheduled_run` returns `false` and inserts nothing for a `Manual` run while one is live. A `Webhook` run is always inserted.
- `interrupt_stale_scheduled_runs` closes stale runs of **other** owners, suspended ones too, as `Error` with detail `interrupted: the process running it stopped`.
- `prune_scheduled_runs` keeps the newest `keep` rows over all folders and never deletes a run that has not ended.

- [ ] **Step 1: Write the failing tests**

`test_scheduled_run.rs`: port the eight tests of `test_automation_run.rs` to the new names, and add `outcome_skipped_round_trips`.

`test_scheduled_jobs.rs`, on `Storage::open_in_memory()` unless stated. Two owners `"a"` and `"b"`, and fixed times:

| Test | Asserts |
| --- | --- |
| `a_due_time_is_claimed_once` | Two `Storage` handles on one file claim the same due time: `Started`, then `NotClaimed`; one run row |
| `a_claim_moves_a_repeating_timer_on` | `next_due` is the new time, `done` is false, `last_fired` is set |
| `a_claimed_one_shot_is_done` | `done` is true; a second claim is `NotClaimed` |
| `a_live_run_skips_the_schedule` | `Skipped`; the newest run is `skipped` with the detail above; the timer moved on |
| `a_skipped_one_shot_stays_due_and_is_recorded_once` | Two claims both `Skipped`, one skipped row, `done` false; after the live run ends the next claim is `Started` |
| `a_live_webhook_run_does_not_hold_the_schedule` | `Started` |
| `a_suspended_run_does_not_hold_the_schedule` | After `heartbeat(.., true)` the claim is `Started` |
| `runs_in_another_folder_do_not_overlap` | `Started` |
| `a_manual_run_is_refused_while_one_is_live` | `false`, no new row; a webhook run returns `true` |
| `only_a_changed_schedule_resets_the_timer` | Same text keeps `next_due` and `done`; new text replaces both |
| `a_lost_run_accepts_no_writes` | After `b` interrupts `a`'s stale run, `a`'s heartbeat, session and finish calls return `false` and the row still says `interrupted...` |
| `an_owner_never_interrupts_its_own_run` | `0` closed, and that run is still live for `a` |
| `pruning_keeps_running_runs` | With `keep = 1`, the running row survives |

- [ ] **Step 2: Run them to see them fail**

Run: `timeout 1500 cargo nextest run -p codemason-storage -E 'test(test_scheduled_jobs::)'`
Expected: does not compile, `Storage` has no such methods.

- [ ] **Step 3: Implement the types, tables and methods**

```sql
CREATE TABLE IF NOT EXISTS scheduled_timers (
  id TEXT NOT NULL, directory TEXT NOT NULL DEFAULT '', schedule TEXT NOT NULL,
  next_due TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0, last_fired TEXT,
  PRIMARY KEY (id, directory));
CREATE TABLE IF NOT EXISTS scheduled_runs (
  id TEXT PRIMARY KEY, source TEXT NOT NULL, job_id TEXT NOT NULL, directory TEXT NOT NULL,
  trigger TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT, outcome TEXT,
  backend TEXT NOT NULL, output_ref TEXT, session_id TEXT, detail TEXT,
  owner TEXT NOT NULL, heartbeat_ms INTEGER NOT NULL, suspended INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS idx_scheduled_runs_job
  ON scheduled_runs(source, job_id, started_at DESC);
```

Times are stored with `to_rfc3339()`. Set `SCHEMA_VERSION` to 29.

- [ ] **Step 4: Run the tests of both files, then `-E 'test(migration) + test(schema_version)'` in `codemason-storage`**

Expected: PASS.

- [ ] **Step 5: Commit** as `Store timers and runs of scheduled jobs`.

---

### Task 2: A job's agent uses its own folder's config

**Files:**
- Modify: `crates/codemason-agent/src/task/mod.rs` (`spawn_in_session`, `spawn_background_mode`, `resolve_subagent_model`), `crates/codemason-agent/src/workflow/steps.rs`
- Test: `crates/codemason-agent/tests/test_spawn_in_session_config.rs`

**Interfaces:**
- Consumes: `SessionProcessor::load_config_for(&Path) -> Arc<Config>`.
- Produces:
  - `spawn_in_session` keeps its signature.
  - `pub(crate) fn incomplete_reply(processor: &SessionProcessor, entry: &TaskEntry, max_steps: u32) -> Option<String>` in `task`, moved unchanged from `workflow::steps::incomplete`, which now calls it.
  - `pub(crate) fn agent_max_steps(processor: &SessionProcessor, config: &Config, agent: &str, working_dir: &Path) -> u32` in `task`, taken from `workflow::steps::max_steps`, which now calls it with the cached config.

- [ ] **Step 1: Write the failing tests**

- `a_job_uses_the_agent_and_model_of_its_folder`: the processor's pinned config has no agent `folder-agent`. A folder under `target/temp/` has `.codemason/codemason.json` defining it with model `ollama/folder-model`. `spawn_in_session` in that folder returns an entry whose `model` is `Some("ollama/folder-model")`, and the task ends `Completed`, using a scripted provider as in `test_automation_runtime.rs`.
- `other_sub_agents_keep_the_process_config`: `spawn_background` of `folder-agent` in the same folder ends `Failed`.

- [ ] **Step 2: Run them**

Run: `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_spawn_in_session_config::)'`
Expected: the first fails with an unknown agent; the second passes already and guards the limit of the change.

- [ ] **Step 3: Implement**

`spawn_background_mode` takes one more argument, `config: Arc<Config>`, used in the three places that call `load_config_cached()` for this spawn: the role lookup, the inner task and `resolve_subagent_model`, which gains a `config: &Config` parameter. `spawn_in_session` passes `load_config_for(working_dir)`; every other caller passes `load_config_cached()`. Update the doc comment of `spawn_in_session`: it serves scheduled jobs of either kind.

- [ ] **Step 4: Run** `-E 'test(test_spawn_in_session_config::) + test(workflow) + test(cron)'` in `codemason-agent`, and `-E 'test(cron)'` in `codemason-app-core`.

Expected: PASS.

- [ ] **Step 5: Commit** as `Run a job's agent with the config of its own folder`.

---

### Task 3: Start, watch and finish one run

**Files:**
- Create: `crates/codemason-agent/src/scheduled/{mod,job,run,backend}.rs`
- Move: `automation/dispatch.rs` to `scheduled/notify.rs`, now taking `&ScheduledRun`
- Modify: `crates/codemason-agent/src/lib.rs`, `automation/mod.rs` (re-exports the moved functions and converts its run for `notify`, until Task 5 deletes it), `session/processor.rs` (`session_config_for`), `crates/codemason-config/src/automation.rs`, `crates/codemason-storage/src/storage.rs` (`SessionKind::ScheduledRun`)
- Test: `crates/codemason-agent/tests/test_scheduled_engine.rs`; rename `test_automation_dispatch.rs` to `test_scheduled_notify.rs` and `test_automation_helpers.rs` to `test_scheduled_backend.rs`

**Interfaces:**
- Consumes: Task 1's storage calls, Task 2's `incomplete_reply` and `agent_max_steps`, `AgentManager::{reserve_session, spawn_in_session, get_task, cancel_agent, suspend_flag_for_session, drain_completed}`.
- Produces:

```rust
// config: new field on AutomationDefinition, serde default, skipped when None
pub directory: Option<PathBuf>,

// storage: SessionKind::ScheduledRun, stored as "scheduled_run"; not in LISTED_SESSION_KINDS

// scheduled/job.rs
pub enum ConfigSource { Live, Fixed(AutomationConfig) }  // Live = processor.load_config_cached()
pub struct Job { pub source: JobSource, pub id: String, pub agent: Option<String>,
    pub prompt: String, pub directory: PathBuf, pub backend: String, pub notify: Vec<DispatchTarget> }
impl Job { pub fn from_config(def: &AutomationDefinition, folder: &Path) -> Self; }

// scheduled/mod.rs
pub struct EngineTiming { pub heartbeat: Duration, pub stale: Duration, pub poll: Duration }
    // Default: 10 s, 60 s, 250 ms
pub enum StartError { Disabled, UnknownJob(String), AlreadyRunning(String), Storage(anyhow::Error) }
pub struct FinishedRun { pub run: ScheduledRun, pub reply: Option<String> }
impl JobEngine {
    pub fn new(processor: Arc<SessionProcessor>, source: ConfigSource, launch_dir: PathBuf) -> Arc<Self>;
    #[doc(hidden)] pub fn with_timing(processor: Arc<SessionProcessor>, source: ConfigSource,
        launch_dir: PathBuf, timing: EngineTiming) -> Arc<Self>;
    pub fn config(&self) -> AutomationConfig;
    pub fn definition(&self, id: &str) -> Option<AutomationDefinition>;   // enabled ones only
    pub async fn run_manual(self: &Arc<Self>, id: &str, folder: &Path) -> Result<ScheduledRun, StartError>;
    pub async fn run_webhook(self: &Arc<Self>, id: &str, folder: &Path, payload: &str) -> Result<ScheduledRun, StartError>;
    pub async fn run_to_end(self: &Arc<Self>, id: &str, folder: &Path) -> Result<FinishedRun, StartError>; // manual
    pub async fn list_runs(&self, id: &str, limit: usize) -> anyhow::Result<Vec<ScheduledRun>>;
    pub async fn get_run(&self, run_id: &str) -> anyhow::Result<Option<ScheduledRun>>;
}
```

`Job::from_config` takes the definition's `directory` if it is set, with a leading `~/` replaced by the home folder, and `folder` otherwise. Stored folders are the canonical path, or the path as given when it does not exist.

`StartError` texts: `scheduled jobs are switched off`, ``no enabled job `<id>` ``, `` `<id>` is already running ``.

One run (`run.rs`), in this order:

1. The folder must be an absolute, existing directory. If not, the run ends as `Error` with detail ``folder `<path>` does not exist`` or ``folder `<path>` is not an absolute path``.
2. Load the folder's config with `load_config_for`. The agent is the job's or `default_agent`.
3. Create a `ScheduledRun` session in the folder, store it on the run, and set its backend from `backend_descriptor`. No agent manager gives detail `sub-agents are not available`.
4. `reserve_session`, then `spawn_in_session` with parent id `scheduled-<run id>`. Nothing else uses that parent, so nobody else can take the finished task away.
5. Every `poll`, check whether `suspend_flag_for_session(session)` is gone; every `heartbeat`, send one with `suspended` = status is `Suspended`. A heartbeat **error** is logged and retried. An answer of `false` means the run is lost: `cancel_agent`, send no more heartbeats, and keep waiting for the flag.
6. When the flag is gone, take the entry with `get_task`, then `drain_completed(parent)`, and only then remove the backend setting. A guard removes it if this code panics.
7. A lost run stops here. Otherwise send one more heartbeat to prove ownership; `false` also stops here.
8. Outcome: `Cancelled` gives `cancelled`; `Completed` with `incomplete_reply` = `None` gives `success`; everything else is `error`, with the reason as detail.
9. On success write the reply to `<output_dir>/<run id>.md` (default `<folder>/log/automation/`), and point `output_ref` at it. On error `output_ref` is the session id.
10. `finish_scheduled_run`; if `true`, notify and log failures, then prune.

- [ ] **Step 1: Write the failing tests**

Fixture: the bare and scripted processors of `test_automation_runtime.rs`, each with an `AgentManager` set, a timing of 50 ms heartbeat, 400 ms stale and 10 ms poll, and folders from `crate::test_temp_dir()`. The scripted provider gets a finish reason and an optional gate that holds its reply.

| Test | Asserts |
| --- | --- |
| `a_successful_run_is_recorded_with_its_output` | Outcome, `session_id`, `ended_at`, and the file holds `automation done` under `log/automation` |
| `a_failed_agent_is_an_error_with_a_reason` | No provider: `Error`, `detail` is not empty, `output_ref` is the session |
| `an_unknown_agent_is_an_error` | `detail` names the agent |
| `a_cut_off_reply_is_an_error` | Finish reason for length: `Error`, detail contains `cut off`, no output file |
| `a_cancelled_agent_is_cancelled` | `cancel_agent` during the gate: `Cancelled` |
| `a_missing_folder_is_an_error_and_the_job_stays` | Detail as in step 1; `definition(id)` is still `Some` |
| `a_home_relative_folder_is_expanded` | With `HOME` set under the lock, `~/site` gives `<home>/site` |
| `a_second_manual_run_is_refused` | `AlreadyRunning` during the gate; `run_webhook` starts |
| `a_disabled_service_and_an_unknown_id_are_refused` | `Disabled`; `UnknownJob`, also for a job with `enabled: false` |
| `a_run_that_was_taken_over_changes_nothing` | During the gate a second owner interrupts the run: the agent ends cancelled, the row still says `interrupted`, no output file, no notification sent to a local listener |
| `the_backend_setting_outlives_a_killed_agent` | `kill_task` and a status forced to `Failed` through `insert_task_for_test`, with the gate still closed: `session_backend_override` is still `Some`; after the gate opens it is `None` |
| `the_backend_setting_is_removed_on_every_way_out` | `None` after success, failure, cancel and a provider that panics |
| `a_run_uses_a_session_that_is_not_listed` | `list_sessions_grouped` does not contain it |
| `the_payload_reaches_the_prompt` | The provider received `run go` for payload `go` |
| `history_is_pruned_to_the_cap` | Cap 3, five runs: three rows |

- [ ] **Step 2: Run them to see them fail**

Run: `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_scheduled_engine::)'`
Expected: does not compile, no module `scheduled`.

- [ ] **Step 3: Implement the module as listed above**

- [ ] **Step 4: Run** `-E 'test(scheduled) + test(automation)'` in `codemason-agent`, and `-E 'test(automation)'` in `codemason-config`.

Expected: PASS. In `test_scheduled_notify.rs` the generic payload's key is now `job_id`.

- [ ] **Step 5: Commit** as `Add the engine that runs scheduled jobs`.

---

### Task 4: The tick

**Files:**
- Modify: `crates/codemason-agent/src/scheduled/{mod,job}.rs`
- Test: `crates/codemason-agent/tests/test_scheduled_tick.rs`

**Interfaces:**
- Consumes: Tasks 1 and 3; `codemason_types::parse_schedule`, `CronSchedule::{advance_next_due, is_one_shot}`.
- Produces:

```rust
impl JobEngine {
    /// Starts the loop. The handle stops it on `stop()` or drop; running jobs go on.
    pub fn start(self: &Arc<Self>) -> EngineHandle;
    #[doc(hidden)] pub async fn tick(self: &Arc<Self>, now: DateTime<Utc>);
    /// Every configured job, with the timer and live state of this process's folder.
    pub async fn jobs(&self) -> anyhow::Result<Vec<JobStatus>>;
}
pub struct JobStatus { pub definition: AutomationDefinition, pub directory: String,
    pub next_due: Option<DateTime<Utc>>, pub running: bool }
```

One tick:

1. `interrupt_stale_scheduled_runs`.
2. Read the config from the source. For each definition with a schedule, in order, ignoring a repeated id (compared without case, warned once per id):
   - A schedule that does not parse is warned about once per text and ignored.
   - The timer's folder is `""` for a one-shot, otherwise the job's folder, with the engine's launch folder as default.
   - If this engine has not yet seen this text for this key, call `set_scheduled_timer` with the parsed `next_due`, and remember the text only after that call succeeds.
   - Read the timer. If its text is not this engine's, log that once and go on. If it is `done` or not due, go on.
   - Paused, because the job or the whole service is switched off: `pass_scheduled_timer`.
   - Otherwise `claim_scheduled_timer`, and on `Started` run it as in Task 3. `next_due` comes from `advance_next_due(timer.next_due, now)`.
3. A storage error is logged and skips only that job until the next tick.

The loop ticks at once, then sleeps `scheduler_tick_secs.max(1)`, read again each time.

- [ ] **Step 1: Write the failing tests** (calling `tick` with chosen times)

| Test | Asserts |
| --- | --- |
| `two_engines_start_a_due_job_once` | Two engines on one database file tick at the same time: one run |
| `a_repeating_job_keeps_its_time_across_a_restart` | `every 24h`: first tick stores it; a new engine 23 h later starts nothing and at 24 h starts one run |
| `a_missed_time_runs_once` | Due time three intervals ago: one run, next due in the future |
| `a_one_shot_runs_once_across_restarts_and_folders` | Engines for folders A, then B: one run |
| `a_repeating_job_has_a_timer_per_launch_folder` | Engines for A and B: one run each, in its own folder |
| `a_job_with_a_directory_runs_there_once` | Engines for A and B, `directory` C: one run, in C |
| `a_paused_job_moves_on_without_a_run` | `enabled: false`, then resumed: no run at once |
| `a_config_change_applies_at_the_next_tick` | `Live` source, pinned config replaced: the new job runs without a restart |
| `an_old_server_config_does_not_reset_the_timer` | Engine 1 `Fixed` with `every 24h`, engine 2 with `every 1h`; both tick every 30 min for 3 h: engine 2 starts its runs and the stored text stays `every 1h` |
| `a_repeated_id_uses_the_first_job` | `nightly` and `Nightly`: only the first prompt reaches the provider |
| `an_invalid_schedule_does_not_stop_other_jobs` | `evry 2m` starts nothing and its `next_due` is `None`; the other job runs |
| `a_stopped_owner_is_closed_and_not_repeated` | A stale run of another owner ends `interrupted`; the job next runs at its next time |
| `the_loop_stops_with_its_handle` | After `stop()` no further run starts |

- [ ] **Step 2: Run them to see them fail**

Run: `timeout 1500 cargo nextest run -p codemason-agent -E 'test(test_scheduled_tick::)'`
Expected: does not compile, no `tick`.

- [ ] **Step 3: Implement `start`, `tick` and `jobs`**

- [ ] **Step 4: Run** the command again. Expected: PASS.

- [ ] **Step 5: Commit** as `Start due jobs from the engine's tick`.

---

### Task 5: The app, the server and the shell use the engine

**Files:**
- Modify: `crates/codemason-app-core/src/app/{state,init,startup,quit,slash}.rs`, `crates/codemason-server/src/routes/{mod,automation,openapi}.rs`, `src/main.rs`, `src/cli.rs`
- Delete: `crates/codemason-agent/src/automation/`
- Test: `test_automation_surface.rs` and `tests/support/mod.rs` (server), `test_automation_command.rs`, `test_startup_services.rs` and `tests/support/mod.rs` (app-core), `tests/test_cli_config_flag.rs`; port `test_automation_runtime.rs` and `test_automation_service.rs` into the Task 3 and 4 files

**Interfaces:**
- Consumes: `JobEngine`, `ConfigSource`, `JobStatus`, `StartError`, `FinishedRun`.
- Produces: `App::job_engine: Arc<JobEngine>`, `App::job_engine_handle: Option<EngineHandle>` (replaces `automation_scheduler`), `AppState::job_engine: Arc<JobEngine>`.

Wiring, one engine per process:

| Where | Source | Folder of a run without its own `directory` |
| --- | --- | --- |
| App, built in `init.rs`, started in `start_background_services` | `Live` | Schedule: launch folder. `/automation run`: `app.cwd_path` |
| `/webapi` | The app's engine | `routes::automation::working_dir(&state)` |
| `cdmn serve` | `Fixed(config.automation_config())` | `working_dir(&state)` |
| `cdmn automation run` | `Fixed`, never started | `ctx.working_dir` |

- [ ] **Step 1: Write the failing tests**

- Server: `a_second_manual_run_answers_409` (a live run seeded in storage with a fresh heartbeat), `the_list_reports_the_stored_due_time_and_a_run_of_another_process`, `a_served_config_is_the_one_it_was_given` (engine `Fixed` with job `in-file`: the list shows it while `state.config` has none).
- App: `run_refuses_a_job_that_is_running`, `list_shows_the_stored_due_time`.
- `test_startup_services.rs`: replace the two automation tests, because the engine now always runs, with `the_engine_starts_with_the_app` (handle is `Some`) and `a_switched_off_service_starts_no_run` (due one-shot, `enabled: false`, 1.5 s: no rows).
- CLI, with `--config`: `automation run` of an unknown id exits 2; with no usable provider a known job exits 1, prints its reason on stderr, and `automation runs` then lists that run as `error`.

- [ ] **Step 2: Run them to see them fail**, with `-E 'test(automation) + test(startup_services)'` in `codemason-server` and `codemason-app-core`, and `-E 'test(cli_config_flag)'` in `codemason`.

- [ ] **Step 3: Implement**

- The routes and `/automation` read jobs from `engine.jobs()`, not from `compute_next_due`. The webhook's rate limit, credential checks and their order stay exactly as they are. `StartError` maps to HTTP: `Disabled` 503, `UnknownJob` 404, `AlreadyRunning` 409, `Storage` 500. In OpenAPI, the run schema gets the fields of `ScheduledRun`, the outcome `skipped`, and the run route a 409.
- `/automation runs` and `cdmn automation runs` gain a reason column from `detail`. Escape it with `mdtable::cell` in the app and `sanitize_terminal` in the shell, because it can quote agent or provider text.
- `handle_automation_command` in `cli.rs` becomes `async` and takes the processor and working folder. `run` calls `run_to_end`, prints the reply on stdout through `sanitize_terminal`, or the reason on stderr. Exit codes: success 0; error, cancelled, switched off or already running 1; usage error or unknown id 2.
- Quitting stops the handle. Runs still going are closed as interrupted by the next engine.
- Delete `automation/` with `AutomationService`. Port its remaining tests; the only assertions that change are the two startup tests above, and `automation_id`, which is now `job_id`.

- [ ] **Step 4: Run the commands of step 2 again, and** `-E 'test(scheduled)'` in `codemason-agent`. Then `cargo clippy --workspace --all-targets`.

Expected: PASS, no warnings.

- [ ] **Step 5: Commit** as `Run automations on the scheduled job engine`.

---

### Task 6: Remove the old data, and document

**Files:**
- Modify: `crates/codemason-storage/src/storage.rs`, `crates/codemason-types/src/{automation,lib}.rs`, `SPEC.md` (19F), `QUICKSTART.md`, `README.md`, `CHANGELOG.md`, `docs/howtos/config.md` (7.39), `docs/howtos/slashcommands/automation.md`, `crates/codemason-server/DOCS.md`
- Delete: `crates/codemason-types/src/automation.rs`, `test_automation_run.rs`, `test_automation_runs_table.rs`, the run tests in `test_cron_automation_lifecycle.rs`
- Test: `crates/codemason-storage/tests/test_scheduled_migration.rs`

**Interfaces:**
- Consumes: nothing new.
- Produces: `fn delete_session_tree(tx: &Connection, id: &str) -> Result<Vec<String>>`, the body of `Storage::delete_session`, which now calls it.

- [ ] **Step 1: Write the failing test** `the_upgrade_removes_old_runs_and_their_sessions`

A file database rewound to version 28 with an `automation_runs` row and these sessions: `old` (kind `automation`, with messages), its sub-agent `old-child`, an archived `automation` session, an interactive session with a message, and a `cron` session. After reopening:

- `automation_runs` does not exist, and `scheduled_runs` is empty.
- `old`, `old-child` and the archived one are gone, with their messages and search entries: searching for a word from `old` finds nothing.
- The interactive and `cron` sessions remain, and searching for the interactive message still finds it.
- Reopening again changes nothing.

- [ ] **Step 2: Run it to see it fail**

Run: `timeout 1500 cargo nextest run -p codemason-storage -E 'test(test_scheduled_migration::)'`
Expected: FAIL, `automation_runs` still exists.

- [ ] **Step 3: Implement**

A function `remove_old_automation_data(&tx)` runs in `migrate` after `record_schema_version`, so that the search index already has its current shape. It calls `delete_session_tree` for each session of kind `automation`, then `DROP TABLE IF EXISTS automation_runs`. Remove the table and its index from `SCHEMA_DDL`, the five `*_automation_run*` methods, `SessionKind::Automation`, `AutomationRun` and `AutomationTrigger`. The tests that used `SessionKind::Automation` use `ScheduledRun`.

- [ ] **Step 4: Run** all of `codemason-storage` and `codemason-types`. Expected: PASS.

- [ ] **Step 5: Update the documents**

- `SPEC.md` 19F: the engine, tables, claim, overlap table, interruption, folders and outcomes. Update its title and contents entry, which name the deleted folder.
- Config and command pages: `directory` with its default and `~/`; times survive a restart; a missed time runs once; the background time limit applies; the exit codes; what `skipped` and `interrupted` mean.
- `CHANGELOG.md`, stated plainly: old automation run history and sessions are deleted at the first start; a second manual run is refused; `automation_id` is `job_id` in HTTP answers and generic webhook notifications; `cdmn automation run` runs the job.

- [ ] **Step 6: Check the whole branch**

```bash
mkdir -p target/temp
timeout 3000 cargo nextest run --workspace --no-fail-fast > target/temp/full-tests.log 2>&1; tail -40 target/temp/full-tests.log
timeout 1500 cargo test --doc
cargo clippy --workspace --all-targets && cargo fmt --check
for s in security-unwraps silent-errors poison-locks inline-tests test-env-isolation file-tool-containment tool-rename shared-guards dead-code-reasons; do scripts/check-$s.sh || echo "FAILED $s"; done
python3 scripts/check-doc-links.py
git status --short
```

Expected: all pass, and the last command shows only intended files. Run the full suite once; read the log rather than running it again.

- [ ] **Step 7: Try it for real**

Build the debug binary. With `HOME` and `XDG_CONFIG_HOME` pointing under `target/temp/`, so that the user's own data is untouched, configure one `every 1m` job and run `cdmn serve` and a second `cdmn serve` on another port in the same folder for three minutes. `cdmn automation runs <id>` must show one run a minute, not two. Without a provider the runs end as `error` with a reason, which is enough for this check.

- [ ] **Step 8: Commit** as `Remove the old automation data and document scheduled jobs`.

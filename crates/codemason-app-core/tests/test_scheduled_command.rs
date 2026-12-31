//! `/scheduled` for the jobs of both sources (spec `openhands` T-016; FR-013,
//! FR-018): what it lists, logs, starts and refuses. How `add` reads its words
//! is tested in `test_scheduled_add_positional.rs`.
//!
//! The tests redirect cwd + `XDG_CONFIG_HOME` into a tempdir so a run never
//! touches the developer's real config.
#![allow(unsafe_code)]
// The test serialiser (`test_lock`) is intentionally held across the async
// `#[tokio::test]` bodies so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]
#![cfg(test)]

use std::sync::MutexGuard;

use chrono::{DateTime, Local, TimeDelta, Utc};
use codemason_agent::storage::RunOwner;
use codemason_app_core::app::App;
use codemason_app_core::scheduled_panel::local_zone;
use codemason_app_core::status_text;
use codemason_types::{AppJob, JobSource, RunOutcome, RunTrigger, ScheduledRun};

#[path = "support/mod.rs"]
mod support;

/// The cwd/env mutations below are process-global; one mutex serialises every
/// test in this binary against them.
/// The process-wide cwd/env lock (see `tests/all.rs`).
fn test_lock() -> MutexGuard<'static, ()> {
    crate::global_env_lock()
}

/// The variable that holds the webhook secret of the job `hook`.
const SECRET_ENV: &str = "SCHEDULED_COMMAND_TEST_SECRET";

/// Restores cwd and the variables the tests set on drop.
struct EnvGuard {
    keys: Vec<(&'static str, Option<String>)>,
    cwd: std::path::PathBuf,
}

impl EnvGuard {
    fn new() -> Self {
        Self {
            keys: vec![
                ("XDG_CONFIG_HOME", std::env::var("XDG_CONFIG_HOME").ok()),
                ("CODEMASON_CONFIG", std::env::var("CODEMASON_CONFIG").ok()),
                (
                    "CODEMASON_CONFIG_CONTENT",
                    std::env::var("CODEMASON_CONFIG_CONTENT").ok(),
                ),
                ("TZ", std::env::var("TZ").ok()),
                (SECRET_ENV, std::env::var(SECRET_ENV).ok()),
            ],
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.keys {
            match v {
                Some(val) => unsafe { std::env::set_var(k, val) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        std::env::set_current_dir(&self.cwd).ok();
    }
}

/// Enter an isolated tempdir project whose user-global config holds `config`.
fn enter_project(
    config: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    EnvGuard,
    tempfile::TempDir,
) {
    let guard = test_lock();
    let env_guard = EnvGuard::new();
    let temp = crate::test_temp_dir().expect("tempdir");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", temp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };
    unsafe { std::env::remove_var(SECRET_ENV) };
    std::env::set_current_dir(temp.path()).expect("set cwd");

    std::fs::create_dir_all(temp.path().join(".codemason")).expect("create .codemason");
    // Privileged sections are honoured only in the user-global config, which
    // XDG_CONFIG_HOME above points into the tempdir.
    let global_dir = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global_dir).expect("create global config dir");
    std::fs::write(global_dir.join("codemason.json"), config).expect("write global config");
    (guard, env_guard, temp)
}

/// The text of the most recent message in the message window.
fn last_message(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default()
}

/// Who owns the runs of [`seed_run`].
const OWNER: &str = "another-process";

/// Records the live run `seed-run` of the config job `job`, as another process
/// would, in the folder of the test.
fn seed_run(app: &App, job: &str, trigger: RunTrigger) {
    seed_run_of(app, "seed-run", JobSource::Config, job, trigger);
}

/// Records the live run `id` of `job`, as [`seed_run`].
fn seed_run_of(app: &App, id: &str, source: JobSource, job: &str, trigger: RunTrigger) {
    let folder = dunce::canonicalize(&app.cwd_path).expect("canonical");
    let run = ScheduledRun::start(
        id.to_string(),
        source,
        job.to_string(),
        folder.display().to_string(),
        trigger,
        "local".to_string(),
    );
    let owner = RunOwner {
        token: OWNER,
        now_ms: Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let started = app.storage.start_scheduled_run(&run, owner);
    assert!(started.expect("seed run"));
}

/// The app of the test, with a session to answer in.
fn make_app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("scheduled-test".to_string());
    app
}

/// Runs `command` and returns the answer.
async fn answer(app: &mut App, command: &str) -> String {
    app.execute_slash_command(command).await;
    last_message(app)
}

/// The cells of the table row of `text` whose cells include `cell`.
fn row_with(text: &str, cell: &str) -> Vec<String> {
    let mut rows = text.lines().map(|line| {
        let line = line.trim_matches('|');
        let cells: Vec<String> = line.split(" | ").map(|it| it.trim().to_string()).collect();
        cells
    });
    rows.find(|cells| cells.iter().any(|it| it == cell))
        .unwrap_or_else(|| panic!("no row with {cell}: {text}"))
}

/// The value of `field` in the table of a detail.
fn field(text: &str, field: &str) -> String {
    row_with(text, field).remove(1)
}

/// Stores the app job `id` of the folder `/work`, due at `due`.
fn store_job(app: &App, id: &str, due: DateTime<Utc>) {
    let job = AppJob::new(
        id.to_string(),
        "general".to_string(),
        "Run the tests".to_string(),
        "/work".to_string(),
        "every 1d",
        Utc::now(),
    );
    let job = AppJob {
        next_due: due,
        ..job.expect("a valid schedule")
    };
    assert!(app.storage.insert_app_job(&job).expect("insert"));
}

const PROJECT: &str = r#"
{
  "defaultAgent": "general",
  "scheduled": {
    "enabled": true,
    "jobs": [
      {
        "id": "on-issue",
        "agent": "general",
        "prompt": "Triage issue {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "local"
      },
      {
        "id": "nightly",
        "trigger": { "kind": "schedule", "schedule": "every 2m" }
      }
    ]
  }
}
"#;

/// A config with a webhook job that has a secret, a backend and a target, one
/// that is off, and one that shares its id with an app job of the tests.
const FACTS: &str = r#"
{
  "defaultAgent": "general",
  "scheduled": {
    "jobs": [
      {
        "id": "hook",
        "name": "Triage",
        "prompt": "Triage {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "docker",
        "directory": "/srv/hook",
        "webhook_secret_env": "SCHEDULED_COMMAND_TEST_SECRET",
        "dispatch": [{ "kind": "slack", "target": "alerts", "token_env": "SOME_TOKEN" }]
      },
      {
        "id": "weekly",
        "agent": "plan",
        "trigger": { "kind": "schedule", "schedule": "every 7d" },
        "enabled": false
      },
      {
        "id": "shared",
        "directory": "/srv/shared",
        "trigger": { "kind": "webhook" }
      }
    ]
  }
}
"#;

// ---------------------------------------------------------------------------
// The list and the details
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_list_shows_every_fact_of_a_job() {
    let (_guard, _env, temp) = enter_project(FACTS);
    let mut app = make_app();
    let due = Utc::now() + TimeDelta::days(1);
    store_job(&app, "tests", due);
    store_job(&app, "resting", due);
    app.scheduled_set_enabled("resting", false).expect("pause");
    seed_run_of(&app, "run-1", JobSource::App, "tests", RunTrigger::Manual);

    let text = answer(&mut app, "/scheduled").await;

    assert_eq!(app.status, status_text::SCHEDULED_LIST);
    let stamp = due.with_timezone(&local_zone(due));
    let stamp = stamp.format("%Y-%m-%d %H:%M %:z").to_string();
    let tests = row_with(&text, "`tests`");
    assert_eq!(tests[1..5], ["app", "general", "every 1d", "on"], "{text}");
    assert!(tests[5].starts_with(&format!("{stamp} (in ")), "{text}");
    assert_eq!(tests[6..], ["/work", "running"], "{text}");
    assert_eq!(
        row_with(&text, "`resting`")[1..],
        ["app", "general", "every 1d", "paused", "-", "/work", "-"],
        "{text}"
    );
    assert_eq!(
        row_with(&text, "`hook`")[1..],
        [
            "config",
            "default",
            "Runs on webhook /scheduled/hook/webhook",
            "on",
            "-",
            "/srv/hook",
            "backend docker; notifies slack; the webhook secret `SCHEDULED_COMMAND_TEST_SECRET` \
             is not set here",
        ],
        "{text}"
    );
    let folder = dunce::canonicalize(temp.path()).expect("canonical");
    let folder = folder.display().to_string();
    assert_eq!(
        row_with(&text, "`weekly`")[1..],
        [
            "config",
            "plan",
            "every 1w",
            "Off in config",
            "-",
            folder.as_str(),
            "-"
        ],
        "{text}"
    );
    assert_eq!(answer(&mut app, "/scheduled list").await, text);
}

#[tokio::test]
async fn an_empty_list_tells_how_to_add_a_job() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = make_app();

    let text = answer(&mut app, "/scheduled").await;

    assert_eq!(
        text,
        "From: /scheduled list\n\nNo scheduled jobs. Add one with `/scheduled add`. Jobs with \
         webhooks or notifications are set up in the config."
    );
}

#[tokio::test]
async fn the_details_show_what_the_list_leaves_out() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();
    store_job(&app, "tests", Utc::now() + TimeDelta::days(1));

    let text = answer(&mut app, "/scheduled detail tests").await;
    assert_eq!(app.status, status_text::SCHEDULED_DETAIL);
    assert_eq!(field(&text, "Folder"), "/work");
    assert_eq!(field(&text, "Session"), "restarts its session each run");
    assert_eq!(field(&text, "Last run"), "never");
    // The detail shows local time, so the year is the local one: near New Year the
    // UTC year is still the old one.
    let year = Local::now().format("%Y-").to_string();
    assert!(field(&text, "Created").starts_with(&year), "{text}");
    assert!(text.trim_end().ends_with("\nRun the tests"), "{text}");

    let text = answer(&mut app, "/scheduled detail hook").await;
    assert_eq!(field(&text, "Name"), "Triage");
    assert_eq!(field(&text, "Notifications"), "slack");
    let secret = field(&text, "Webhook secret");
    assert_eq!(secret, format!("`{SECRET_ENV}` (not set)"));
    assert!(text.trim_end().ends_with("\nTriage {{payload}}"), "{text}");

    unsafe { std::env::set_var(SECRET_ENV, "s3cret-value") };
    let text = answer(&mut app, "/scheduled detail hook").await;
    let secret = field(&text, "Webhook secret");
    assert_eq!(secret, format!("`{SECRET_ENV}` (set)"));
}

/// The fence of the prompt is longer than any in it, so all of it is shown as
/// code, with its own fences.
#[tokio::test]
async fn a_prompt_with_a_code_block_stays_in_one_block() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = make_app();
    for (id, prompt, fence) in [
        ("bare", "Run\n\n```\nls\n```\n\nthen stop", "````"),
        ("long", "Run\n````sh\nls\n````\nand ``` too", "`````"),
    ] {
        app.scheduled_add(id, "general", "every 1d", prompt, true)
            .expect("stored");
        let text = answer(&mut app, &format!("/scheduled detail {id}")).await;
        let block = format!("**Prompt:**\n\n{fence}\n{prompt}\n{fence}");
        assert!(text.ends_with(&block), "{text}");
    }
}

#[tokio::test]
async fn a_prompt_cannot_break_a_table() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = make_app();

    let command = "/scheduled add count general every 1d \"cat a | wc\nand | more\"";
    let text = answer(&mut app, command).await;

    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    assert!(
        text.ends_with("| Prompt | \"cat a \\| wc and \\| more\" |\n"),
        "{text}"
    );
}

#[tokio::test]
async fn times_are_local() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    // No daylight saving time, and half an hour off, so no other zone fits.
    // chrono reads `TZ` only on Unix; elsewhere the test takes the zone of the
    // system.
    unsafe { std::env::set_var("TZ", "Asia/Kolkata") };
    let mut app = make_app();
    let due: DateTime<Utc> = "2099-01-02T09:00:00Z".parse().expect("an instant");
    // chrono looks at `TZ` again after a second at most.
    for _ in 0..40 {
        if !cfg!(unix) || local_zone(due).local_minus_utc() == 19_800 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let local_due = due.with_timezone(&Local);
    let next_due = local_due.format("%Y-%m-%d %H:%M %:z").to_string();
    let starts = format!("at {}", local_due.to_rfc3339());
    let offset_now = Local::now().format(" %:z").to_string();
    #[cfg(unix)]
    {
        assert_eq!(next_due, "2099-01-02 14:30 +05:30");
        assert_eq!(starts, "at 2099-01-02T14:30:00+05:30");
        assert_eq!(offset_now, " +05:30");
    }
    store_job(&app, "tests", due);
    seed_run_of(&app, "run-1", JobSource::App, "tests", RunTrigger::Manual);
    let once = "/scheduled add once general at 2099-01-02T09:00:00Z \"Run\"";
    let added = answer(&mut app, once).await;
    let list = answer(&mut app, "/scheduled list").await;
    let detail = answer(&mut app, "/scheduled detail once").await;
    let log = answer(&mut app, "/scheduled log").await;

    assert_eq!(field(&added, "Next due"), next_due);
    let shown = format!("{next_due} (in ");
    assert!(row_with(&list, "`tests`")[5].starts_with(&shown), "{list}");
    let once = row_with(&list, "`once`");
    assert_eq!(once[3], starts);
    assert!(field(&detail, "Next due").starts_with(&shown), "{detail}");
    assert!(field(&detail, "Created").ends_with(&offset_now), "{detail}");
    let started = row_with(&log, "`tests`").remove(0);
    assert!(
        started.trim_start_matches("| ").ends_with(&offset_now),
        "{log}"
    );
    #[cfg(unix)]
    for text in [added, list, detail, log] {
        assert!(!text.contains("+00:00"), "{text}");
    }
}

#[tokio::test]
async fn list_shows_the_stored_due_time() {
    let (_guard, _env, temp) = enter_project(PROJECT);
    let mut app = make_app();
    let due = Utc::now() + TimeDelta::days(3);
    let folder = dunce::canonicalize(temp.path()).expect("canonical");
    let stored =
        app.storage
            .set_scheduled_timer("nightly", &folder.display().to_string(), "every 2m", due);
    stored.expect("seed the timer");
    let shown = due.with_timezone(&local_zone(due));
    let shown = shown.format("%Y-%m-%d %H:%M %:z").to_string();

    let text = answer(&mut app, "/scheduled").await;
    assert!(text.contains(&shown), "{shown} is shown: {text}");

    // Switched off, it does not run next.
    let off = PROJECT.replacen("\"enabled\": true", "\"enabled\": false", 1);
    let global = temp.path().join(".config/codemason/codemason.json");
    std::fs::write(global, off).expect("write global config");
    *app.session_processor.cached_config.lock() = None;
    let text = answer(&mut app, "/scheduled").await;
    assert_eq!(row_with(&text, "`nightly`")[4], "Off in config", "{text}");
    assert!(!text.contains(&shown), "no next time: {text}");
}

// ---------------------------------------------------------------------------
// Changing jobs, and names
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_config_job_cannot_be_changed_here() {
    let (_guard, _env, temp) = enter_project(FACTS);
    let mut app = make_app();
    let file = temp.path().join(".config/codemason/codemason.json");
    // As the config names it: Windows takes the `..` out of the path.
    let place = std::path::absolute(&file).expect("absolute");

    for (command, status) in [
        ("remove", "scheduled: remove refused"),
        ("enable", "scheduled: enable refused"),
        ("disable", "scheduled: disable refused"),
    ] {
        let text = answer(&mut app, &format!("/scheduled {command} weekly")).await;
        let refusal = format!(
            "From: /scheduled {command}\n\n[warn] `weekly` is set up in `{}`: change it there",
            place.display()
        );
        assert_eq!(text, refusal);
        assert_eq!(app.status, status);
    }
    let session = app.scheduled_set_reset_session("config:weekly", false);
    assert!(session.expect_err("refused").contains("change it there"));

    assert_eq!(std::fs::read_to_string(&file).expect("read"), FACTS);
    let text = answer(&mut app, "/scheduled").await;
    assert_eq!(row_with(&text, "`weekly`")[4], "Off in config", "{text}");
}

/// The answer names the job, not what was typed to find it.
#[tokio::test]
async fn pausing_and_resuming_tell_the_id_of_the_job() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = make_app();
    store_job(&app, "tests", Utc::now() + TimeDelta::days(1));

    let text = answer(&mut app, "/scheduled disable app:tests").await;
    assert_eq!(
        text,
        "From: /scheduled disable\n\n[pause] Scheduled job `tests` paused."
    );
    assert_eq!(app.status, status_text::SCHEDULED_DISABLED);
    let text = answer(&mut app, "/scheduled enable app:tests").await;
    assert_eq!(
        text,
        "From: /scheduled enable\n\n[ok] Scheduled job `tests` resumed."
    );
    assert_eq!(app.status, status_text::SCHEDULED_ENABLED);
}

/// Changing a job finds it by its definition alone. So it works while the runs,
/// which the list also asks for, cannot be read.
#[tokio::test]
async fn a_change_does_not_read_the_whole_list() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();
    store_job(&app, "tests", Utc::now() + TimeDelta::days(1));
    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch("DROP TABLE scheduled_runs")
            .expect("drop");
    }
    app.scheduled_jobs().expect_err("the list needs the runs");

    app.scheduled_set_enabled("tests", false).expect("paused");
    app.scheduled_set_reset_session("app:tests", false)
        .expect("changed");
    app.scheduled_delete("tests").expect("deleted");
    let refused = app.scheduled_delete("weekly").expect_err("of the config");
    assert!(refused.contains("change it there"), "{refused}");
}

#[tokio::test]
async fn a_config_of_no_file_is_called_the_config() {
    let (_guard, _env, _temp) = enter_project("{}");
    unsafe { std::env::set_var("CODEMASON_CONFIG_CONTENT", FACTS) };
    let mut app = make_app();

    let refused = app.scheduled_delete("weekly");

    let told = "`weekly` is set up in the config: change it there";
    assert_eq!(refused, Err(told.to_string()));
}

#[tokio::test]
async fn a_shared_id_asks_for_its_prefix() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();
    store_job(&app, "shared", Utc::now() + TimeDelta::days(1));
    seed_run_of(&app, "run-a", JobSource::App, "shared", RunTrigger::Manual);
    seed_run_of(
        &app,
        "run-c",
        JobSource::Config,
        "shared",
        RunTrigger::Webhook,
    );

    for command in ["detail", "run", "log", "enable", "disable", "remove"] {
        let text = answer(&mut app, &format!("/scheduled {command} shared")).await;
        assert_eq!(
            text,
            format!(
                "From: /scheduled {command}\n\n[warn] two jobs are named `shared`: use \
                 `app:shared` or `config:shared`"
            )
        );
    }

    let text = answer(&mut app, "/scheduled detail app:shared").await;
    assert_eq!(field(&text, "Folder"), "/work");
    let text = answer(&mut app, "/scheduled detail config:shared").await;
    assert_eq!(field(&text, "Folder"), "/srv/shared");
    let text = answer(&mut app, "/scheduled log app:shared").await;
    assert!(
        text.contains("| manual |") && !text.contains("| webhook |"),
        "{text}"
    );
    let text = answer(&mut app, "/scheduled run app:shared").await;
    assert!(text.contains("`shared` is already running"), "{text}");
    answer(&mut app, "/scheduled disable app:shared").await;
    assert_eq!(app.status, status_text::SCHEDULED_DISABLED);
    let kept = app.scheduled_set_reset_session("app:shared", false);
    kept.expect("changed");
    let job = app.storage.app_job("shared").expect("read").expect("a job");
    assert!(!job.enabled && !job.reset_session, "{job:?}");
    answer(&mut app, "/scheduled remove app:shared").await;
    assert_eq!(app.status, status_text::SCHEDULED_REMOVED);
    assert_eq!(app.storage.list_app_jobs().expect("read"), []);
}

#[tokio::test]
async fn an_app_job_may_take_the_id_of_a_config_job() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();

    answer(&mut app, "/scheduled add hook general every 1d \"Run\"").await;

    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    assert!(app.storage.app_job("hook").expect("read").is_some());
}

// ---------------------------------------------------------------------------
// The log
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_log_shows_both_sources() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();
    seed_run_of(&app, "run-1", JobSource::App, "tests", RunTrigger::Manual);
    seed_run(&app, "on-issue", RunTrigger::Webhook);

    let text = answer(&mut app, "/scheduled log").await;

    assert_eq!(app.status, status_text::SCHEDULED_LOG);
    let columns = "| Started | Job | Source | Trigger | Outcome | Backend | Reason |";
    assert!(text.contains(columns), "{text}");
    let row = ["app", "manual", "running", "local", "-"];
    assert_eq!(row_with(&text, "`tests`")[2..7], row, "{text}");
    let row = ["config", "webhook", "running", "local", "-"];
    assert_eq!(row_with(&text, "`on-issue`")[2..7], row, "{text}");
}

#[tokio::test]
async fn the_log_of_one_job_shows_only_its_runs() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();
    seed_run_of(&app, "run-1", JobSource::App, "tests", RunTrigger::Manual);
    seed_run(&app, "on-issue", RunTrigger::Webhook);

    let text = answer(&mut app, "/scheduled log on-issue").await;

    assert!(text.contains("`on-issue`"), "{text}");
    assert!(!text.contains("`tests`"), "{text}");
}

#[tokio::test]
async fn log_reports_empty_history() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();

    let text = answer(&mut app, "/scheduled log on-issue").await;

    assert!(
        text.contains("No execution log entries for job `on-issue`"),
        "empty history reported: {text}"
    );
    assert_eq!(app.status, status_text::SCHEDULED_LOG_EMPTY);
}

#[tokio::test]
async fn log_lists_persisted_history() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();

    // Seed a durable run record directly, then read it back through the command.
    seed_run(&app, "on-issue", RunTrigger::Webhook);
    let detail = Some("cut off | at\nthe limit");
    let ended =
        app.storage
            .finish_scheduled_run("seed-run", OWNER, RunOutcome::Error, detail, None);
    assert!(ended.expect("finish run"));

    let text = answer(&mut app, "/scheduled log on-issue").await;

    assert!(text.contains("error"), "outcome listed: {text}");
    assert!(text.contains("local"), "backend listed: {text}");
    assert!(
        text.contains("| cut off \\| at the limit |"),
        "the reason stays in its cell: {text}"
    );
    assert_eq!(app.status, status_text::SCHEDULED_LOG);
}

// ---------------------------------------------------------------------------
// Starting a job
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_refuses_a_job_that_is_running() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();
    seed_run(&app, "on-issue", RunTrigger::Manual);

    let text = answer(&mut app, "/scheduled run on-issue").await;

    assert!(text.contains("already running"), "refusal: {text}");
    assert_eq!(app.status, status_text::scheduled_refused("run"));
    let runs = app
        .storage
        .list_scheduled_runs(JobSource::Config, "on-issue", 10);
    assert_eq!(runs.expect("list").len(), 1, "nothing started");
}

#[tokio::test]
async fn run_starts_a_job_in_the_focused_project() {
    let (_guard, _env, temp) = enter_project(PROJECT);
    let focused = temp.path().join("focused");
    std::fs::create_dir(&focused).expect("project folder");
    let mut app = make_app();
    app.cwd_path = focused.clone();

    let text = answer(&mut app, "/scheduled run on-issue").await;

    assert_eq!(app.status, status_text::scheduled_run("on-issue"));
    let runs = app
        .storage
        .list_scheduled_runs(JobSource::Config, "on-issue", 10);
    let runs = runs.expect("list");
    assert_eq!(runs.len(), 1);
    assert!(text.contains(&runs[0].id));
    let focused = dunce::canonicalize(&focused).expect("canonical");
    assert_eq!(std::path::Path::new(&runs[0].directory), focused);
}

#[tokio::test]
async fn run_refuses_a_job_that_is_off_in_the_config() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();

    let text = answer(&mut app, "/scheduled run weekly").await;

    assert!(text.contains("`weekly` is off in the config"), "{text}");
    assert_eq!(app.status, status_text::scheduled_refused("run"));
}

#[tokio::test]
async fn an_unknown_job_is_not_run() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();

    let text = answer(&mut app, "/scheduled run nosuch").await;

    assert!(text.contains("no scheduled job `nosuch`"), "{text}");
    assert_eq!(app.status, status_text::scheduled_refused("run"));
}

// ---------------------------------------------------------------------------
// Secrets, help and the old names
// ---------------------------------------------------------------------------

#[tokio::test]
async fn no_secret_value_is_shown() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    unsafe { std::env::set_var(SECRET_ENV, "s3cret-value") };
    let mut app = make_app();
    seed_run(&app, "hook", RunTrigger::Webhook);

    for command in [
        "list",
        "detail hook",
        "log",
        "log hook",
        "run hook",
        "run weekly",
    ] {
        let text = answer(&mut app, &format!("/scheduled {command}")).await;
        assert!(text.contains("hook") || command == "run weekly", "{text}");
        assert!(!text.contains("s3cret-value"), "{command}: {text}");
    }
}

#[tokio::test]
async fn help_lists_the_subcommands() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();

    let text = answer(&mut app, "/scheduled help").await;

    let subcommands = app.get_command_suggestions("scheduled");
    assert_eq!(subcommands.len(), 9);
    for sub in subcommands {
        let usage = format!("/scheduled {sub}");
        assert!(text.contains(&usage), "help must mention {usage}: {text}");
    }
    let config = "Jobs with webhooks or notifications are set up in the `scheduled` block";
    assert!(text.contains(config), "{text}");
    assert_eq!(app.status, status_text::SCHEDULED_HELP);
}

#[tokio::test]
async fn the_old_commands_are_unknown() {
    let (_guard, _env, _temp) = enter_project(PROJECT);
    let mut app = make_app();
    let unknown = answer(&mut app, "/nosuchcommand list").await;
    assert_eq!(app.status, status_text::unknown_command("nosuchcommand"));

    let removed = ["cron", "automation"]; // old-name-ok: proves that the commands are gone
    for old in removed {
        let text = answer(&mut app, &format!("/{old} list")).await;
        assert_eq!(text, unknown.replace("nosuchcommand", old));
        assert_eq!(app.status, status_text::unknown_command(old));
        assert_eq!(app.get_command_suggestions(old), [] as [String; 0]);
    }
}

#[tokio::test]
async fn a_damaged_job_is_told_and_can_be_removed() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();
    for id in ["broken", "tests"] {
        store_job(&app, id, Utc::now() + TimeDelta::days(1));
    }
    app.storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'broken'")
        .expect("damage the row");

    let text = answer(&mut app, "/scheduled").await;
    row_with(&text, "`tests`");
    assert!(text.contains("[warn] scheduled job `broken`"), "{text}");
    assert!(text.contains("/scheduled remove app:broken"), "{text}");

    let text = answer(&mut app, "/scheduled remove app:broken").await;
    assert!(text.contains("`broken` deleted"), "{text}");
    let text = answer(&mut app, "/scheduled").await;
    assert!(!text.contains("broken"), "{text}");
    row_with(&text, "`tests`");
}

/// A damaged job still has its id: a job of the config with that id is not taken for
/// it.
#[tokio::test]
async fn the_id_of_a_damaged_job_still_asks_for_its_prefix() {
    let (_guard, _env, _temp) = enter_project(FACTS);
    let mut app = make_app();
    store_job(&app, "shared", Utc::now() + TimeDelta::days(1));
    app.storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'shared'")
        .expect("damage the row");

    for command in ["detail", "run", "log", "enable", "disable", "remove"] {
        let text = answer(&mut app, &format!("/scheduled {command} shared")).await;
        assert!(
            text.contains("[warn] two jobs are named `shared`"),
            "{command}: {text}"
        );
    }
    let runs = app.storage.list_recent_runs(None, 10).expect("runs");
    assert!(runs.is_empty(), "{runs:?}");
    let text = answer(&mut app, "/scheduled detail config:shared").await;
    assert_eq!(field(&text, "Folder"), "/srv/shared");

    let text = answer(&mut app, "/scheduled remove app:shared").await;
    assert!(text.contains("`shared` deleted"), "{text}");
    let text = answer(&mut app, "/scheduled detail shared").await;
    assert_eq!(field(&text, "Folder"), "/srv/shared");
}

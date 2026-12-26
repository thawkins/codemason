//! `/drift` command tests (spec `driftwatch` T-006; FR-009, FR-011 to FR-013,
//! FR-021 to FR-023, AC-12).
//!
//! Every test runs in an isolated tempdir project with its own
//! `XDG_CONFIG_HOME`, under the binary-wide env lock. The lock also keeps these
//! tests apart from each other, because the watcher's stop switch is shared by
//! the whole process.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use codemason_agent::drift;
use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_storage::NewDriftCheck;
use serde_json::{Value, json};

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{EnvGuard, app_with_session, enter_project, last_message};

/// The session [`app_with_session`] opens.
const SESSION: &str = "slash-support";
const LABELS: [&str; 6] = ["ok", "exploring", "repeating", "stuck", "scope", "offtask"];
const PROJECT_CONFIG: &str = r#"{ "defaultAgent": "general" }"#;

/// Clears the process-wide stop when a test ends, also when it fails.
struct ResumeOnDrop;

impl Drop for ResumeOnDrop {
    fn drop(&mut self) {
        drift::resume_all();
    }
}

/// An app in an isolated project. Fields drop in order, so the lock goes last.
struct Fixture {
    app: App,
    _resume: ResumeOnDrop,
    _env: EnvGuard,
    temp: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Fixture {
    /// A fixture whose user-global config has `section` as `drift_watch`.
    fn new(section: &Value) -> Self {
        let (lock, env, temp) = enter_project(PROJECT_CONFIG);
        drift::resume_all();
        let fixture = Self {
            app: app_with_session(),
            _resume: ResumeOnDrop,
            _env: env,
            temp,
            _lock: lock,
        };
        fixture.write_global(section);
        fixture
    }

    fn global_config(&self) -> PathBuf {
        self.temp.path().join(".config/codemason/codemason.json")
    }

    fn write_global(&self, section: &Value) {
        let path = self.global_config();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("config dir");
        std::fs::write(path, json!({"drift_watch": section}).to_string()).expect("global config");
    }

    /// Puts a directory where the config file should be, so saving fails.
    fn block_global(&self) {
        std::fs::remove_file(self.global_config()).expect("remove config");
        std::fs::create_dir(self.global_config()).expect("blocking directory");
    }

    fn saved_section(&self) -> Value {
        let text = std::fs::read_to_string(self.global_config()).expect("global config");
        serde_json::from_str::<Value>(&text).expect("json")["drift_watch"].clone()
    }

    /// Runs a command and returns its reply.
    async fn run(&mut self, command: &str) -> String {
        self.app.execute_slash_command(command).await;
        let reply = last_message(&self.app);
        assert!(reply.starts_with("From: /drift"), "{command}: {reply}");
        reply
    }

    fn add(&self, check: &NewDriftCheck) {
        let id = self.app.storage.add_drift_check(check).expect("add check");
        assert!(id.is_some(), "the session exists");
    }

    /// The labels of the session's checks, newest first.
    fn labels(&self) -> Vec<Option<String>> {
        self.app
            .storage
            .recent_drift_checks(SESSION, 100)
            .expect("checks")
            .into_iter()
            .map(|row| row.label)
            .collect()
    }
}

fn good_check(step: i64, score: f64) -> NewDriftCheck {
    NewDriftCheck {
        session_id: SESSION.to_string(),
        step,
        model: "typed-decisions".to_string(),
        state: format!("REQUEST: do it\nRECENT ACTIONS, newest first:\n1. step {step}"),
        questions: json!({"on_task": {"type": "noul", "instructions": "old wording"}}).to_string(),
        answers: Some(json!({"on_task": 0.5}).to_string()),
        drift_score: Some(score),
        latency_ms: 10,
        error: None,
    }
}

fn failed_check(step: i64, error: &str) -> NewDriftCheck {
    NewDriftCheck {
        answers: None,
        drift_score: None,
        error: Some(error.to_string()),
        ..good_check(step, 0.0)
    }
}

/// A Laya stand-in that reports `model`; returns its address and how many
/// requests it has had.
async fn laya(model: &'static str) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let app = axum::Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async move { axum::Json(json!({"status": "ok", "model": model})) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (address, hits)
}

/// An address on which nothing listens.
fn dead_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    format!("http://{}", listener.local_addr().expect("address"))
}

// -- /drift on and /drift off -------------------------------------------------

#[tokio::test]
async fn test_on_saves_log_and_names_the_loaded_model() {
    let (address, _) = laya("typed-decisions").await;
    let mut f = Fixture::new(&json!({"mode": "off", "base_url": address, "every_steps": 7}));

    let reply = f.run("/drift on").await;

    assert!(reply.contains("watcher is on"), "{reply}");
    assert!(reply.contains("next turn"), "{reply}");
    assert!(reply.contains("`typed-decisions`"), "{reply}");
    assert!(!reply.contains("systemctl"), "{reply}");
    assert_eq!(
        f.saved_section(),
        json!({"mode": "log", "base_url": address, "every_steps": 7})
    );
    // AC-12: the project has its own config file, and it is left alone.
    let project = f.temp.path().join(".codemason/codemason.json");
    assert_eq!(
        std::fs::read_to_string(project).expect("project config"),
        PROJECT_CONFIG
    );
    let turn = f.app.session_processor.load_config_for(f.temp.path());
    assert_eq!(
        turn.drift_watch.as_ref().expect("section").mode,
        codemason_config::drift_watch::DriftWatchMode::Log,
        "the next turn sees the new mode"
    );
}

#[tokio::test]
async fn test_on_with_no_server_says_on_and_how_to_start_it() {
    let address = dead_address();
    let mut f = Fixture::new(&json!({"base_url": address}));

    let reply = f.run("/drift on").await;

    assert!(reply.contains("watcher is on"), "{reply}");
    assert!(reply.contains("not answering"), "{reply}");
    assert!(reply.contains(&address), "{reply}");
    assert!(reply.contains("systemctl --user start laya"), "{reply}");
    assert!(reply.contains("still be loading its model"), "{reply}");
    assert_eq!(f.saved_section()["mode"], "log");
}

#[tokio::test]
async fn test_on_with_another_model_loaded_names_both() {
    let (address, _) = laya("other-model").await;
    let mut f = Fixture::new(&json!({"base_url": address, "model": "wanted-model"}));

    let reply = f.run("/drift on").await;

    assert!(reply.contains("watcher is on"), "{reply}");
    assert!(reply.contains("`other-model`"), "{reply}");
    assert!(reply.contains("`wanted-model`"), "{reply}");
}

#[tokio::test]
async fn test_on_that_cannot_save_is_not_on_and_resumes_nothing() {
    let (address, hits) = laya("typed-decisions").await;
    let mut f = Fixture::new(&json!({"mode": "log", "base_url": address}));
    drift::stop_all();
    f.block_global();

    let reply = f.run("/drift on").await;

    assert!(reply.contains("could not be saved"), "{reply}");
    assert!(reply.contains("not on"), "{reply}");
    assert!(!reply.contains("watcher is on"), "{reply}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    std::fs::remove_dir(f.global_config()).expect("unblock");
    f.write_global(&json!({"mode": "log", "base_url": address}));
    let status = f.run("/drift").await;
    assert!(status.contains("stopped in this process"), "{status}");
}

#[tokio::test]
async fn test_on_with_a_remote_address_saves_but_does_not_contact_it() {
    let mut f = Fixture::new(&json!({"base_url": "http://user:hunter2@192.168.1.10:8000"}));

    let reply = f.run("/drift on").await;

    assert!(reply.contains("must be a loopback address"), "{reply}");
    assert!(!reply.contains("watcher is on"), "{reply}");
    assert!(
        !reply.contains("not answering"),
        "it was not asked: {reply}"
    );
    assert!(!reply.contains("hunter2"), "{reply}");
    assert_eq!(f.saved_section()["mode"], "log");

    let status = f.run("/drift").await;
    assert!(status.contains("loopback"), "{status}");
    assert!(!status.contains("hunter2"), "{status}");
}

#[tokio::test]
async fn test_on_overridden_by_the_environment_does_not_claim_to_be_on() {
    let (address, hits) = laya("typed-decisions").await;
    let mut f = Fixture::new(&json!({"base_url": address}));
    let content = json!({"drift_watch": {"mode": "off"}}).to_string();
    // env-isolation: the fixture holds the env lock and restores this variable.
    unsafe { std::env::set_var("CODEMASON_CONFIG_CONTENT", content) };

    let reply = f.run("/drift on").await;

    assert!(!reply.contains("watcher is on"), "{reply}");
    assert!(reply.contains("CODEMASON_CONFIG_CONTENT"), "{reply}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn test_off_saves_off_and_keeps_the_checks() {
    let mut f = Fixture::new(&json!({"mode": "log"}));
    f.add(&good_check(5, 0.4));

    let reply = f.run("/drift off").await;

    assert!(reply.contains("watcher is off"), "{reply}");
    assert!(reply.contains("at once"), "{reply}");
    assert!(!reply.contains("restarts"), "{reply}");
    assert_eq!(f.saved_section()["mode"], "off");
    assert_eq!(f.labels().len(), 1, "FR-023: the check is kept");
    let status = f.run("/drift").await;
    assert!(status.contains("watcher is off."), "{status}");

    // Only the process-wide stop is left once the config says `log` again.
    f.write_global(&json!({"mode": "log"}));
    f.app.session_processor.invalidate_config_cache();
    let status = f.run("/drift").await;
    assert!(status.contains("stopped in this process"), "{status}");
}

#[tokio::test]
async fn test_off_that_cannot_save_is_off_until_restart() {
    let mut f = Fixture::new(&json!({"mode": "log"}));
    f.block_global();

    let reply = f.run("/drift off").await;

    assert!(
        reply.contains("off only until codemason restarts"),
        "{reply}"
    );
    std::fs::remove_dir(f.global_config()).expect("unblock");
    f.write_global(&json!({"mode": "log"}));
    let status = f.run("/drift").await;
    assert!(status.contains("stopped in this process"), "{status}");
}

#[tokio::test]
async fn test_off_overridden_by_the_environment_is_off_until_restart() {
    let mut f = Fixture::new(&json!({"mode": "log"}));
    let content = json!({"drift_watch": {"mode": "log"}}).to_string();
    // env-isolation: the fixture holds the env lock and restores this variable.
    unsafe { std::env::set_var("CODEMASON_CONFIG_CONTENT", content) };

    let reply = f.run("/drift off").await;

    assert!(
        reply.contains("off only until codemason restarts"),
        "{reply}"
    );
    assert!(reply.contains("CODEMASON_CONFIG_CONTENT"), "{reply}");
    assert_eq!(f.saved_section()["mode"], "off");
    assert_eq!(drift::stop_in_effect(None), Some(drift::DriftStop::Process));
}

/// AC-11, and the reply must not run into the answer being streamed.
#[tokio::test]
async fn test_off_runs_during_a_turn_in_a_message_of_its_own() {
    let mut f = Fixture::new(&json!({"mode": "log"}));
    let delta = |text: &str| Event::TextDelta {
        session_id: SESSION.to_string(),
        text: text.to_string(),
    };
    f.app.session.is_processing = true;
    f.app.handle_event(delta("The answer ")).await;
    f.app.handle_event(delta("starts here")).await;

    let rejected = f
        .app
        .run_or_queue_slash_command("/drift  Off".to_string())
        .await;

    assert_eq!(rejected, None);
    assert!(f.app.session.input_queue.is_empty(), "not queued");
    assert_eq!(drift::stop_in_effect(None), Some(drift::DriftStop::Process));
    assert_eq!(f.saved_section()["mode"], "off");
    assert!(f.app.session.is_processing, "the turn goes on");
    let reply = last_message(&f.app);
    assert!(reply.starts_with("From: /drift"), "{reply}");

    f.app.handle_event(delta(" and goes ")).await;
    f.app.handle_event(delta("on")).await;

    let texts: Vec<String> = f
        .app
        .session
        .messages
        .iter()
        .map(codemason_types::message::Message::text_content)
        .collect();
    assert_eq!(
        texts,
        ["The answer starts here", reply.as_str(), " and goes on"]
    );
}

#[tokio::test]
async fn test_other_drift_commands_queue_during_a_turn() {
    let mut f = Fixture::new(&json!({"mode": "off"}));
    f.app.session.is_processing = true;

    for command in ["/drift on", "/drift", "/drift label ok"] {
        let _ = f.app.run_or_queue_slash_command(command.to_string()).await;
    }

    let queued: Vec<&str> = f
        .app
        .session
        .input_queue
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert_eq!(queued, ["/drift on", "/drift", "/drift label ok"]);
    assert_eq!(f.saved_section()["mode"], "off");
}

#[tokio::test]
async fn test_on_clears_an_earlier_off() {
    let mut f = Fixture::new(&json!({"base_url": dead_address()}));
    f.run("/drift off").await;
    f.run("/drift on").await;

    let status = f.run("/drift").await;

    assert!(status.contains("watcher is on."), "{status}");
    assert!(!status.contains("stopped"), "{status}");
}

// -- /drift -------------------------------------------------------------------

#[tokio::test]
async fn test_status_shows_settings_counts_and_the_last_five_checks() {
    let (address, hits) = laya("typed-decisions").await;
    let mut f = Fixture::new(&json!({
        "mode": "log", "base_url": address, "model": "my-model", "every_steps": 7
    }));
    f.app
        .storage
        .create_session("other", "/work")
        .expect("session");
    f.add(&NewDriftCheck {
        session_id: "other".to_string(),
        ..good_check(777, 0.1)
    });
    for step in [11, 12, 13, 14] {
        f.add(&good_check(step, 0.256));
    }
    f.run("/drift label stuck").await;
    f.add(&failed_check(15, "HTTP 500:\nbad | gateway"));
    f.add(&good_check(16, 1.0));

    let reply = f.run("/drift").await;

    assert!(reply.contains("watcher is on."), "{reply}");
    assert!(reply.contains(&address), "{reply}");
    assert!(reply.contains("`my-model`"), "{reply}");
    assert!(reply.contains("every 7 tool steps"), "{reply}");
    assert!(
        reply.contains("7 checks, 1 failed, 1 labelled"),
        "all sessions: {reply}"
    );
    let rows: Vec<&str> = reply
        .lines()
        .filter(|line| line.starts_with("| 1"))
        .collect();
    assert_eq!(
        rows,
        [
            "| 16 | 1.00 | - |",
            "| 15 | failed: HTTP 500: bad \\| gateway | - |",
            "| 14 | 0.26 | stuck |",
            "| 13 | 0.26 | - |",
            "| 12 | 0.26 | - |",
        ],
        "{reply}"
    );
    // The port of the server is random and can contain the number.
    let reply = reply.replace(&address, "");
    assert!(!reply.contains("777"), "another session's check: {reply}");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the server is not asked");
}

#[tokio::test]
async fn test_status_with_an_unusable_address_says_no_check_can_run() {
    let mut f = Fixture::new(&json!({"mode": "log", "base_url": "http://192.168.1.10:8000"}));

    // Being stopped as well does not make `/drift on` alone enough.
    for stopped in [false, true] {
        if stopped {
            drift::stop_all();
        }
        let reply = f.run("/drift").await;
        assert!(
            reply.contains(
                "watcher is on, but no check can run until the address is changed. \
                 Then run `/drift on`."
            ),
            "{reply}"
        );
        assert!(!reply.contains("starts it again"), "{reply}");
    }
}

#[tokio::test]
async fn test_status_off_with_no_checks() {
    let mut f = Fixture::new(&json!({}));

    let reply = f.run("/drift").await;

    assert!(reply.contains("watcher is off."), "{reply}");
    assert!(reply.contains("0 checks, 0 failed, 0 labelled"), "{reply}");
    assert!(reply.contains("no checks"), "{reply}");
}

// -- /drift label -------------------------------------------------------------

#[tokio::test]
async fn test_label_names_the_check_it_labelled() {
    let mut f = Fixture::new(&json!({"mode": "off"}));
    f.add(&good_check(5, 0.1));
    f.add(&good_check(10, 0.456));
    // More failures than the status lists, so the search must not stop early.
    for step in 11..=20 {
        f.add(&failed_check(step, "refused"));
    }

    let reply = f.run("/drift label OffTask").await;

    assert!(reply.contains("step 10"), "{reply}");
    assert!(reply.contains("0.46"), "{reply}");
    assert!(reply.contains("`offtask`"), "{reply}");
    let labels: Vec<String> = f.labels().into_iter().flatten().collect();
    assert_eq!(labels, ["offtask"]);

    f.run("/drift label ok").await;
    let labels: Vec<String> = f.labels().into_iter().flatten().collect();
    assert_eq!(labels, ["ok"], "a second label replaces the first");
}

#[tokio::test]
async fn test_missing_or_unknown_label_lists_the_six_and_changes_nothing() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));

    for command in ["/drift label", "/drift label wrong", "/drift help"] {
        let reply = f.run(command).await;
        for label in LABELS {
            assert!(
                reply.contains(&format!("\n- `{label}` - ")),
                "{command} must explain {label}: {reply}"
            );
        }
        assert_eq!(f.labels(), [None], "{command}");
    }
}

#[tokio::test]
async fn test_every_listed_label_is_accepted() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    for label in LABELS {
        f.run(&format!("/drift label {label}")).await;
        assert_eq!(f.labels(), [Some(label.to_string())]);
    }
}

#[tokio::test]
async fn test_label_without_a_successful_check_says_so() {
    let mut f = Fixture::new(&json!({}));
    f.add(&failed_check(5, "refused"));

    let reply = f.run("/drift label ok").await;

    assert!(reply.contains("no successful check"), "{reply}");
    assert_eq!(f.labels(), [None]);
}

// -- /drift export ------------------------------------------------------------

fn exported(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .expect("exported file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
        .collect()
}

#[tokio::test]
async fn test_export_writes_the_labelled_checks() {
    let mut f = Fixture::new(&json!({"mode": "off"}));
    f.add(&good_check(5, 0.1));
    f.run("/drift label ok").await;
    f.add(&good_check(10, 0.9));
    f.run("/drift label offtask").await;
    f.add(&good_check(15, 0.9));
    // The session works in its own directory, not in the process directory.
    let work = f.temp.path().join("work");
    std::fs::create_dir(&work).expect("session directory");
    f.app.session.directory = work.clone();

    let reply = f.run("/drift export my labels.jsonl").await;

    let path = work.join("my labels.jsonl");
    assert!(reply.contains("2 lines"), "{reply}");
    assert!(reply.contains(&path.display().to_string()), "{reply}");
    let questions = json!({"on_task": {"type": "noul", "instructions": "old wording"}});
    assert_eq!(
        exported(&path),
        [
            json!({
                "state": good_check(5, 0.1).state,
                "questions": questions,
                "expected": {"on_task": true, "out_of_scope": false, "progress": "progressing"}
            }),
            json!({
                "state": good_check(10, 0.9).state,
                "questions": questions,
                "expected": {"on_task": false, "out_of_scope": true, "progress": "progressing"}
            }),
        ]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "it holds prompts and commands");
    }
}

#[tokio::test]
async fn test_export_never_overwrites() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    f.run("/drift label ok").await;
    let path = f.temp.path().join("kept.jsonl");
    std::fs::write(&path, "precious").expect("existing file");

    let reply = f.run(&format!("/drift export {}", path.display())).await;

    assert!(reply.contains("already exists"), "{reply}");
    assert!(!reply.contains("Wrote"), "{reply}");
    assert_eq!(std::fs::read_to_string(&path).expect("file"), "precious");
}

#[tokio::test]
async fn test_export_expands_the_home_directory() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    f.run("/drift label ok").await;
    let home = f.temp.path().join("home");
    std::fs::create_dir(&home).expect("home");
    let before = std::env::var_os("HOME");
    // env-isolation: the fixture holds the env lock; HOME is put back below.
    unsafe { std::env::set_var("HOME", &home) };
    let reply = f.run("/drift export ~/out.jsonl").await;
    match before {
        Some(value) => unsafe { std::env::set_var("HOME", value) },
        None => unsafe { std::env::remove_var("HOME") },
    }

    assert!(reply.contains("1 line "), "{reply}");
    assert_eq!(exported(&home.join("out.jsonl")).len(), 1);
}

#[tokio::test]
async fn test_export_without_labels_or_a_path_writes_nothing() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    let path = f.temp.path().join("none.jsonl");

    let reply = f.run("/drift export none.jsonl").await;
    assert!(reply.contains("No check has a label"), "{reply}");
    assert!(!path.exists());

    let reply = f.run("/drift export").await;
    assert!(reply.contains("/drift export <path>"), "{reply}");
}

#[tokio::test]
async fn test_export_to_a_missing_directory_reports_the_failure() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    f.run("/drift label ok").await;

    let reply = f.run("/drift export missing/out.jsonl").await;

    assert!(reply.contains("Export failed"), "{reply}");
    assert!(!reply.contains("Wrote"), "{reply}");
}

#[tokio::test]
async fn test_export_with_an_unusable_row_leaves_no_file() {
    let mut f = Fixture::new(&json!({}));
    f.add(&good_check(5, 0.1));
    f.app
        .storage
        .label_latest_drift_check(SESSION, "from-the-future")
        .expect("label");

    let reply = f.run("/drift export out.jsonl").await;

    assert!(reply.contains("Export failed"), "{reply}");
    assert!(reply.contains("`from-the-future`"), "{reply}");
    assert!(!f.temp.path().join("out.jsonl").exists());
}

// -- Registration -------------------------------------------------------------

#[tokio::test]
async fn test_unknown_subcommand_shows_usage() {
    let mut f = Fixture::new(&json!({}));
    let reply = f.run("/drift frobnicate").await;
    assert!(reply.contains("Unknown subcommand"), "{reply}");
    assert!(reply.contains("on|off|label|export|help"), "{reply}");
}

#[test]
fn test_drift_is_offered_with_its_subcommands() {
    let app = support::make_app();
    let subcommands = ["on", "off", "label", "export", "help"];
    assert_eq!(app.get_command_suggestions("drift"), subcommands);
    let entry = codemason_agent::tool::command_catalog::COMMAND_CATALOG
        .iter()
        .find(|entry| entry.trigger == "drift")
        .expect("catalog entry");
    assert_eq!(entry.subcommands, subcommands);
}

//! Background services started at launch (`App::start_background_services`,
//! `App::run_startup`), as the removed terminal UI's `run_tui` started them:
//!
//! - the spec manager is installed on the App and the session processor;
//! - the scheduled job engine runs, and starts nothing while the service is off;
//! - the background code-index startup delivers its result to the App;
//! - startup removes stale pasted-image temp files from `target/temp`.
//!
//! Each test runs in its own scratch directory under `target/temp`, made the
//! process cwd and the user config/home dirs while it holds the binary-wide
//! env lock (taken by `scratch_env`): every one of these services resolves its paths from the cwd.

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; this is the one
// sanctioned test use (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]

#[path = "support/mod.rs"]
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use codemason_app_core::app::{App, StartupSession};
use codemason_app_core::status_text;

/// Restores the cwd and the environment a test changed, even if it panics.
struct ScratchEnv {
    cwd: PathBuf,
    vars: Vec<(&'static str, Option<OsString>)>,
    dir: PathBuf,
    /// Held for the guard's lifetime; declared last so it is released only
    /// after the cwd and variables are restored.
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for ScratchEnv {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.cwd); // INTENTIONAL: best-effort restore
        for (name, value) in &self.vars {
            match value {
                // SAFETY: `self._lock` serialises every env mutation.
                Some(v) => unsafe { std::env::set_var(name, v) },
                // SAFETY: `self._lock` serialises every env mutation.
                None => unsafe { std::env::remove_var(name) },
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir); // INTENTIONAL: best-effort scratch cleanup
    }
}

/// Take the binary-wide env lock and make a fresh scratch dir the cwd,
/// `HOME` and `XDG_CONFIG_HOME`; the returned guard holds the lock, so a test
/// must not take it again.
fn scratch_env(tag: &str) -> ScratchEnv {
    let lock = crate::global_env_lock();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/temp")
        .join(format!("startup-services-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: start from an empty dir
    std::fs::create_dir_all(dir.join("project")).expect("scratch project");
    let names = [
        "HOME",
        "XDG_CONFIG_HOME",
        "CODEMASON_CONFIG",
        "CODEMASON_CONFIG_CONTENT",
    ];
    let guard = ScratchEnv {
        cwd: std::env::current_dir().expect("cwd"),
        vars: names.iter().map(|n| (*n, std::env::var_os(n))).collect(),
        dir: dir.clone(),
        _lock: lock,
    };
    std::env::set_current_dir(dir.join("project")).expect("enter scratch project");
    // SAFETY: `guard` holds the env lock.
    unsafe {
        std::env::set_var("HOME", dir.join("home"));
        std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
        // An inherited override would bypass the scratch config below.
        std::env::remove_var("CODEMASON_CONFIG");
        std::env::remove_var("CODEMASON_CONFIG_CONTENT");
    }
    // The startup prefetch must not reach the live connector catalogue.
    std::fs::create_dir_all(dir.join("config/codemason")).expect("scratch config dir");
    std::fs::write(
        dir.join("config/codemason/codemason.json"),
        r#"{"connectors":{"enabled":false}}"#,
    )
    .expect("scratch config");
    guard
}

/// An app whose store-index fetcher is offline with no endpoints, so the
/// startup prefetch fails fast instead of reaching the live stores.
fn offline_app() -> App {
    let mut app = support::make_app();
    app.set_plugin_store_fetcher(Arc::new(codemason_plugins::FixtureStoreFetcher::new()));
    app
}

/// Make the processor's cached config switch scheduled jobs on or off, with one
/// job that is due.
fn set_scheduled(app: &App, enabled: bool) {
    let mut config = codemason_config::Config::default();
    config.scheduled = Some(codemason_config::scheduled::ScheduledConfig {
        enabled,
        scheduler_tick_secs: 1,
        jobs: vec![
            serde_json::from_str(
                r#"{ "id": "launch", "prompt": "p",
                     "trigger": { "kind": "schedule", "schedule": "at 2020-01-01T00:00:00Z" } }"#,
            )
            .expect("job"),
        ],
        ..Default::default()
    });
    set_config(app, config);
}

/// Make `config` the processor's cached config.
fn set_config(app: &App, config: codemason_config::Config) {
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_install_the_spec_manager() {
    let _env = scratch_env("spec");
    let mut app = offline_app();

    app.start_background_services();

    let root = std::env::current_dir().expect("cwd").join("specs");
    let on_app = app.spec_manager.as_ref().expect("spec manager on the App");
    assert_eq!(on_app.root(), root.as_path());
    let on_processor = app
        .session_processor
        .spec_manager
        .get()
        .expect("spec manager on the processor");
    assert_eq!(on_processor.root(), root.as_path());
}

/// The runs of the job [`set_scheduled`] configures.
fn runs(app: &App) -> Vec<codemason_types::ScheduledRun> {
    let runs = app
        .storage
        .list_scheduled_runs(codemason_types::JobSource::Config, "launch", 10);
    runs.expect("list runs")
}

/// Waits until the job `launch` has started.
async fn wait_for_a_run(app: &App) {
    let since = std::time::Instant::now();
    while runs(app).is_empty() {
        assert!(since.elapsed() < Duration::from_secs(10), "no run started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn the_engine_starts_with_the_app() {
    let _env = scratch_env("engine");
    let mut app = offline_app();
    set_scheduled(&app, true);
    assert!(app.job_engine_handle.is_none(), "not before the services");

    app.start_background_services();

    assert!(app.job_engine_handle.is_some(), "the engine runs");
    wait_for_a_run(&app).await;
}

/// Without a hosted `backends` entry it makes no connection.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn the_sandbox_cleanup_runs_until_the_app_quits() {
    let _env = scratch_env("janitor");
    let mut app = offline_app();
    assert!(app.sandbox_janitor.is_none(), "not before the services");
    app.start_background_services();
    assert!(app.sandbox_janitor.is_some());
    let processor = Arc::clone(&app.session_processor);
    app.stop_services_on_quit_within(&processor, Duration::from_secs(5))
        .await;
    assert!(app.sandbox_janitor.is_none());
}

/// The price source accepts the connection and never answers. Neither the start
/// nor the exit waits for it.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn the_price_refresh_runs_until_the_app_quits() {
    let _env = scratch_env("prices");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let mut app = offline_app();
    app.refresh_prices_from(codemason_agent::cost::RefreshSource {
        url: format!("http://{}/", listener.local_addr().expect("address")),
        ..Default::default()
    });
    assert!(app.price_refresh.is_none(), "not before the services");
    app.start_background_services();

    let patience = Duration::from_secs(10);
    let accepted = tokio::time::timeout(patience, listener.accept()).await;
    let (mut connection, _) = accepted.expect("no download").expect("a connection");
    let refresh = app.price_refresh.as_ref().expect("the refresh runs");
    assert!(!refresh.is_finished());

    let processor = Arc::clone(&app.session_processor);
    let since = std::time::Instant::now();
    app.stop_services_on_quit_within(&processor, Duration::from_secs(5))
        .await;
    assert!(since.elapsed() < Duration::from_secs(2));
    assert!(app.price_refresh.is_none());
    // The connection ends with the download.
    let mut request = Vec::new();
    let read = tokio::io::AsyncReadExt::read_to_end(&mut connection, &mut request);
    let ended = tokio::time::timeout(patience, read).await;
    assert!(ended.is_ok(), "the download goes on");
}

/// Any test may start the services, so an app by itself has no price source.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn an_app_without_a_price_source_downloads_no_prices() {
    let _env = scratch_env("no-prices");
    let mut app = offline_app();
    app.start_background_services();
    assert!(app.price_refresh.is_none());
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn quitting_empties_the_code_index_log() {
    let _env = scratch_env("index-log");
    let mut app = offline_app();
    let root = std::env::current_dir().expect("cwd");
    let index_dir = root.join(".codemason/codeindex");
    let index =
        codemason_codeindex::CodeIndex::open(&codemason_codeindex::types::CodeIndexConfig {
            enabled: true,
            project_root: root,
            index_dir: index_dir.clone(),
            scan_config: codemason_codeindex::types::ScanConfig::default(),
        });
    // Kept open here as well, as a thread that outlives the App would.
    let index = Arc::new(index.expect("open the index"));
    app.code_index = Some(Arc::clone(&index));
    let log_size = || {
        std::fs::metadata(index_dir.join("index.db-wal"))
            .expect("log")
            .len()
    };
    assert!(log_size() > 0, "creating the tables wrote to the log");

    let processor = Arc::clone(&app.session_processor);
    app.stop_services_on_quit_within(&processor, Duration::from_secs(5))
        .await;

    assert_eq!(log_size(), 0);
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn a_switched_off_service_starts_no_run() {
    let _env = scratch_env("engine-off");
    let mut app = offline_app();
    set_scheduled(&app, false);

    app.start_background_services();
    assert!(app.job_engine_handle.is_some(), "it waits for a change");
    tokio::time::sleep(Duration::from_millis(1500)).await;

    assert_eq!(runs(&app), []);
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_skip_scheduled_jobs_without_a_block() {
    let env = scratch_env("auto-absent");
    let mut app = offline_app();
    set_config(&app, codemason_config::Config::default());
    // The first thing a tick does with the database is to close such a run.
    let abandoned = codemason_types::ScheduledRun::start(
        "abandoned".to_string(),
        codemason_types::JobSource::Config,
        "launch".to_string(),
        "/nowhere".to_string(),
        codemason_types::RunTrigger::Schedule,
        "local".to_string(),
    );
    let gone = codemason_storage::RunOwner {
        token: "gone",
        now_ms: 0,
        stale_before_ms: 0,
    };
    let recorded = app.storage.start_scheduled_run(&abandoned, gone);
    assert!(recorded.expect("record a run"));

    app.start_background_services();
    assert!(app.job_engine_handle.is_some(), "it waits for a block");
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let runs = runs(&app);
    assert_eq!(runs.len(), 1, "no `scheduled` block means no run");
    assert!(!runs[0].is_terminal(), "and no access to the database");
    let refused = app.job_engine.run_manual("launch", &env.dir).await;
    assert!(
        matches!(
            refused,
            Err(codemason_agent::scheduled::StartError::Disabled)
        ),
        "{refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_start_scheduled_jobs_when_enabled_is_omitted() {
    let _env = scratch_env("auto-omitted");
    let mut app = offline_app();
    let config = serde_json::from_str(
        r#"{ "scheduled": { "jobs": [{
            "id": "launch", "prompt": "p",
            "trigger": { "kind": "schedule", "schedule": "at 2020-01-01T00:00:00Z" }
        }] } }"#,
    )
    .expect("parse config");
    set_config(&app, config);

    app.start_background_services();

    // A present block is on unless it sets `enabled: false`.
    wait_for_a_run(&app).await;
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_deliver_the_code_index_result() {
    let _env = scratch_env("codeindex");
    let mut app = offline_app();
    // As at launch, the first session exists before the services start, so
    // the outcome has a transcript to land in.
    app.open_startup_session(&StartupSession::New);

    app.start_background_services();
    assert!(
        app.code_index_startup_pending(),
        "the code index is starting"
    );
    app.await_code_index_startup().await;

    assert!(!app.code_index_startup_pending(), "the result was applied");
    assert!(
        app.code_index.is_some(),
        "the default config enables the index"
    );
    let transcript: String = app
        .session
        .messages
        .iter()
        .map(codemason_agent::message::Message::text_content)
        .collect();
    assert!(
        transcript.contains("Code index: enabled"),
        "the outcome is reported: {transcript}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_run_startup_removes_stale_pasted_image_files() {
    let _env = scratch_env("clipboard");
    let temp = std::env::current_dir().expect("cwd").join("target/temp");
    std::fs::create_dir_all(&temp).expect("temp dir");
    let stale = temp.join("codemason_paste_stale.png");
    let fresh = temp.join("codemason_paste_fresh.png");
    std::fs::write(&stale, b"old").expect("stale file");
    std::fs::write(&fresh, b"new").expect("fresh file");
    let two_days_ago = SystemTime::now() - Duration::from_hours(48);
    filetime::set_file_mtime(&stale, filetime::FileTime::from_system_time(two_days_ago))
        .expect("age the stale file");
    let mut app = offline_app();

    app.run_startup(
        &StartupSession::New,
        Vec::new(),
        codemason_agent::StartupTimings::new(),
    )
    .await;

    assert!(
        !stale.exists(),
        "a pasted image older than a day is removed"
    );
    assert!(fresh.exists(), "a recent pasted image is kept");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_run_startup_warns_about_an_unknown_execution_backend() {
    let env = scratch_env("backend");
    std::fs::write(
        env.dir.join("config/codemason/codemason.json"),
        r#"{"connectors":{"enabled":false},"execution_backend":"dockerr"}"#,
    )
    .expect("scratch config");
    let mut app = offline_app();

    app.run_startup(
        &StartupSession::New,
        Vec::new(),
        codemason_agent::StartupTimings::new(),
    )
    .await;

    let warning = app
        .session_processor
        .load_config_for(&app.cwd_path)
        .unknown_execution_backend_warning()
        .expect("the backend is not known");
    // `[warn]` keeps the line up until the setting is fixed.
    assert_eq!(app.status, status_text::startup_warning(&warning));
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_prefetch_the_store_indexes() {
    let _env = scratch_env("prefetch");
    let mut app = offline_app();

    app.start_background_services();

    let cache = app.store_cache.lock().expect("store cache");
    let codex = cache.plugin(codemason_plugins::StoreKind::Codex);
    assert!(
        codex.in_flight.is_some()
            || !matches!(codex.data, codemason_app_core::app::SlotData::Empty),
        "the Codex index fetch was started: {codex:?}"
    );
    assert!(
        cache.connectors().in_flight.is_none(),
        "the disabled connector catalogue is not fetched"
    );
}

/// Create a linked-worktree-shaped checkout under `parent`: `.git` is a file
/// (as git writes it for a linked worktree) and there is no `.codemason`
/// directory, which is exactly what a codemason session worktree looks like.
fn linked_worktree(parent: &Path) -> PathBuf {
    let worktree = parent.join("worktrees/session-branch");
    std::fs::create_dir_all(&worktree).expect("create worktree");
    std::fs::write(
        worktree.join(".git"),
        "gitdir: /nowhere/.git/worktrees/session-branch\n",
    )
    .expect("write .git file");
    std::fs::write(
        worktree.join("lib.rs"),
        "pub fn leaf() -> i32 {\n    7\n}\n",
    )
    .expect("write source");
    worktree
}

/// Runs git in `dir`, asserting success, and returns its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A real repository at `parent/repo` and a real linked worktree of it at
/// `parent/session-branch`, whose `.git` is the file git writes. Returns the
/// worktree's path.
///
/// The repository has no `.gitignore`, which is the case that matters: the
/// agent's state directory is then whatever codemason itself does about it.
fn real_worktree(parent: &Path) -> PathBuf {
    let repo = parent.join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("lib.rs"), "pub fn leaf() -> i32 {\n    7\n}\n").expect("source");
    git(&repo, &["add", "lib.rs"]);
    git(&repo, &["commit", "--quiet", "-m", "initial"]);
    let worktree = parent.join("session-branch");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            &worktree.display().to_string(),
            "-b",
            "session-branch",
        ],
    );
    worktree
}

/// What the session's own changes are, as the worktree guards see them
/// (`Cleanup`, `project prune`, the delete-session removal and `autofix_add`
/// all run this same command).
fn worktree_changes(worktree: &Path) -> String {
    git(
        worktree,
        &["status", "--porcelain", "--untracked-files=normal"],
    )
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_a_worktree_sessions_index_does_not_make_the_worktree_dirty() {
    let env = scratch_env("worktree-clean");
    let worktree = real_worktree(&env.dir);
    assert_eq!(
        worktree_changes(&worktree),
        "",
        "the fixture worktree starts clean"
    );
    let mut app = offline_app();

    app.open_new_session_in(worktree.clone())
        .expect("focus a session in the worktree");

    assert!(
        worktree.join(".codemason/codeindex").is_dir(),
        "the worktree got its own index"
    );
    assert_eq!(
        worktree_changes(&worktree),
        "",
        "codemason's own state directory is not the session's uncommitted work"
    );
    // The guard must still see the work the session really did: a worktree is
    // only removable while nothing in it would be discarded.
    std::fs::write(
        worktree.join("lib.rs"),
        "pub fn leaf() -> i32 {\n    8\n}\n",
    )
    .expect("edit the source");
    assert!(
        worktree_changes(&worktree).contains("lib.rs"),
        "an edited tracked file is still a change: {}",
        worktree_changes(&worktree)
    );
    app.stop_project_services();
    drop(app.code_index_watch_session.take());
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_focusing_a_worktree_session_opens_its_own_code_index() {
    let env = scratch_env("worktree-index");
    let worktree = linked_worktree(&env.dir);
    let mut app = offline_app();
    assert!(
        !worktree.join(".codemason").exists(),
        "a fresh session worktree has no .codemason directory"
    );

    app.open_new_session_in(worktree.clone())
        .expect("focus a session in the worktree");

    assert!(
        worktree.join(".codemason/codeindex").is_dir(),
        "the worktree is its own project and gets its own index directory"
    );
    assert!(
        app.session_processor.code_index_for(&worktree).is_some(),
        "the worktree's sessions resolve a live code index"
    );
    assert!(
        app.code_index.is_some(),
        "the focused project's index is the App's live index"
    );
    app.stop_project_services();
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_codeindex_toggle_registers_where_the_tools_look() {
    let env = scratch_env("worktree-codeindex-toggle");
    let worktree = linked_worktree(&env.dir);
    let mut app = offline_app();
    app.open_new_session_in(worktree.clone())
        .expect("focus a session in the worktree");

    app.execute_slash_command("/codeindex off").await;
    assert!(app.code_index.is_none(), "off drops the live index");
    assert!(
        app.session_processor.code_index_for(&worktree).is_none(),
        "off drops the registry entry the tools resolve, not just the App field"
    );

    app.execute_slash_command("/codeindex on").await;
    assert_eq!(app.status, status_text::CODEINDEX_ON);
    assert!(app.code_index.is_some(), "on opens an index");
    assert!(
        app.session_processor.code_index_for(&worktree).is_some(),
        "on binds the index where the agent's tool context looks for it"
    );

    if let Some(mut session) = app.code_index_watch_session.take() {
        session.stop();
    }
    app.stop_project_services();
}

/// The code index and MCP reports go to the session that was selected when
/// the services started, not to the one selected when they arrive; closed
/// meanwhile, that session shows them when it is opened again.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_reports_go_to_the_session_selected_at_launch() {
    use codemason_agent::mcp::McpClient;

    let _env = scratch_env("startup-reports");
    for closed in [false, true] {
        let mut app = offline_app();
        app.open_startup_session(&StartupSession::New);
        let a = app.session.session_id.clone().expect("session A");
        app.start_background_services();
        app.open_new_session().expect("session B");
        let b = app.session.session_id.clone().expect("session B");
        if closed {
            app.switch_to_session(&a).expect("select A");
            app.close_focused_session().expect("close A");
        }

        app.await_code_index_startup().await;
        let mut client = McpClient::new();
        client.register_connected_for_tests("alpha", Vec::new());
        app.session_processor
            .mcp_client
            .set(Arc::new(tokio::sync::RwLock::new(client)))
            .map_err(|_| ())
            .expect("mcp client set once");
        app.report_mcp_startup().await;

        let text = |app: &App| -> String {
            app.session
                .messages
                .iter()
                .map(codemason_agent::message::Message::text_content)
                .collect()
        };
        assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
        assert_eq!(text(&app), "", "closed: {closed}: nothing in B");
        if !closed {
            let parked = app
                .background
                .iter()
                .find(|view| view.session_id.as_deref() == Some(a.as_str()))
                .expect("A is parked");
            assert!(parked.unread, "A is marked unread");
        }
        app.switch_to_session(&a).expect("select A");
        let in_a = text(&app);
        assert!(in_a.contains("Code index: enabled"), "{closed}: {in_a}");
        assert!(in_a.contains("| alpha | stdio |"), "{closed}: {in_a}");
        app.stop_project_services();
        drop(app.code_index_watch_session.take());
    }
}

/// A resumed session is selected only after the services started; the reports
/// are still its own.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_reports_go_to_a_resumed_session() {
    let _env = scratch_env("startup-reports-resume");
    let mut app = offline_app();
    let stored = app
        .session_processor
        .session_manager
        .create_session(std::env::current_dir().expect("cwd"))
        .expect("stored session")
        .id;
    app.run_startup(
        &StartupSession::Resume(stored.clone()),
        Vec::new(),
        codemason_agent::StartupTimings::new(),
    )
    .await;
    assert_eq!(app.startup_session.as_deref(), Some(stored.as_str()));
    app.stop_project_services();
    drop(app.code_index_watch_session.take());
}

/// The startup index belongs to the launch *project*, not to the directory the
/// process was started in.
///
/// `apply_code_index_startup` parks the startup index under the canonical
/// project root, so an index rooted at a launch subdirectory would name a
/// project the App never handles and would store its files outside the
/// project's own state directory. A launch at the project root itself hits the
/// same disagreement on Windows, where `current_dir()` carries no verbatim
/// (`\\?\`) prefix but a canonical project root does; a subdirectory reproduces
/// it on every platform.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_index_belongs_to_the_project_not_the_launch_subdirectory() {
    let env = scratch_env("startup-subdir-index");
    let project = env.dir.join("project");
    // Make the scratch project its own project root, as the launch checkout is.
    std::fs::create_dir_all(project.join(".git")).expect(".git");
    std::fs::create_dir_all(project.join("src")).expect("src");
    std::fs::write(
        project.join("src/lib.rs"),
        "pub fn leaf() -> i32 {\n    1\n}\n",
    )
    .expect("src");
    let project = project.canonicalize().expect("canonical project");
    // env-isolation: scratch_env holds the binary-wide env lock for this test
    std::env::set_current_dir(project.join("src")).expect("launch from the subdirectory");

    let mut app = offline_app();
    app.open_startup_session(&StartupSession::New);
    app.start_background_services();

    app.await_code_index_startup().await;

    let index = app.code_index.as_ref().expect("the startup index opens");
    assert_eq!(
        index.project_root(),
        project.as_path(),
        "the startup index is rooted at the project, not at the directory codemason was launched from"
    );
    assert!(
        project.join(".codemason/codeindex").is_dir(),
        "the index is stored in the project's own state directory"
    );
    assert!(
        !project.join("src/.codemason").exists(),
        "nothing is created in the launch subdirectory"
    );
    drop(app.code_index_watch_session.take());
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_startup_services_do_not_overwrite_a_focused_worktree_index() {
    let env = scratch_env("worktree-startup");
    let launch = env.dir.join("project");
    // Make the scratch project its own project root, as the launch checkout is.
    std::fs::create_dir_all(launch.join(".git")).expect(".git");
    let launch = launch.canonicalize().expect("canonical launch project");
    let worktree = linked_worktree(&env.dir);
    let worktree = worktree.canonicalize().expect("canonical worktree");
    let mut app = offline_app();
    app.open_startup_session(&StartupSession::New);
    app.start_background_services();
    // Focus a worktree session before the launch index has been delivered.
    app.open_new_session_in(worktree.clone())
        .expect("focus a session in the worktree");

    app.await_code_index_startup().await;

    let live = app
        .code_index
        .as_ref()
        .expect("the worktree's index stays the live one");
    assert_eq!(live.project_root(), worktree.as_path());
    assert!(
        app.code_index_watch_session.is_some(),
        "the worktree keeps its watcher"
    );
    let parked = app
        .project_services
        .get(&launch)
        .expect("the launch project's services are parked");
    assert_eq!(
        parked
            .code_index
            .as_ref()
            .map(|index| index.project_root().to_path_buf()),
        Some(launch.clone()),
        "the startup result is parked for the launch project, not installed over the worktree"
    );
    assert!(
        app.session_processor.code_index_for(&launch).is_some(),
        "a launch-project session still resolves the launch index"
    );
    assert!(
        app.session_processor.code_index_for(&worktree).is_some(),
        "the worktree's sessions still resolve their own index"
    );
    app.stop_project_services();
    drop(app.code_index_watch_session.take());
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_codeindex_on_from_a_subdirectory_indexes_the_whole_project() {
    let env = scratch_env("codeindex-subdir");
    let project = env.dir.join("project");
    std::fs::create_dir_all(project.join(".git")).expect(".git");
    std::fs::create_dir_all(project.join("src")).expect("src");
    std::fs::write(
        project.join("src/lib.rs"),
        "pub fn leaf() -> i32 {\n    1\n}\n",
    )
    .expect("src");
    let project = project.canonicalize().expect("canonical project");
    let mut app = offline_app();
    app.open_startup_session(&StartupSession::New);
    app.open_new_session_in(project.join("src"))
        .expect("focus a session in the project's src directory");

    app.execute_slash_command("/codeindex on").await;

    let index = app.code_index.as_ref().expect("the index opens");
    assert_eq!(
        index.project_root(),
        project.as_path(),
        "the index belongs to the project, not to the subdirectory the prompt is in"
    );
    assert!(
        project.join(".codemason/codeindex").is_dir(),
        "the index is stored at the project root"
    );
    assert!(
        !project.join("src/.codemason").exists(),
        "nothing is created in the subdirectory"
    );
    assert!(
        app.session_processor.code_index_for(&project).is_some(),
        "every session in the project resolves the index it exposes"
    );
    drop(app.code_index_watch_session.take());
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins the cwd for the whole test
async fn test_codeindex_off_after_startup_unbinds_the_launch_index() {
    let env = scratch_env("codeindex-off-startup");
    let launch = env.dir.join("project");
    std::fs::create_dir_all(launch.join(".git")).expect(".git");
    let launch = launch.canonicalize().expect("canonical launch project");
    let mut app = offline_app();
    app.open_startup_session(&StartupSession::New);
    app.start_background_services();
    app.await_code_index_startup().await;
    assert!(app.code_index.is_some(), "startup opened the launch index");
    assert!(
        app.session_processor.code_index_for(&launch).is_some(),
        "the launch project resolves the index startup installed"
    );

    app.execute_slash_command("/codeindex off").await;

    assert!(
        app.session_processor.code_index_for(&launch).is_none(),
        "off unbinds the launch index itself, not only a registry entry"
    );
    app.stop_project_services();
}

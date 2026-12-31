//! `run_gui` honours the launch's startup choice: the App handed to the
//! window has the resumed session focused for `cdmn session resume <id>`,
//! and a fresh session for `cdmn --new`. The window itself needs a display,
//! so a stand-in host receives the launch.

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; this is the one
// sanctioned test use (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]

#[path = "support/mod.rs"]
mod support;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::StartupTimings;
use codemason_agent::cost::RefreshSource;
use codemason_app_core::app::StartupSession;
use codemason_gui::{GuiOptions, main_thread_channel, run_gui};
use codemason_types::cost::CostPart;

/// Restores the environment variables and the cwd a test changed, even if
/// it panics, then releases the env lock it holds (the lock field is
/// declared last).
struct EnvRestore {
    vars: Vec<(&'static str, Option<OsString>)>,
    cwd: Option<PathBuf>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        if let Some(cwd) = &self.cwd
            && let Err(e) = std::env::set_current_dir(cwd)
        {
            eprintln!("could not restore cwd {}: {e}", cwd.display());
        }
        for (name, value) in &self.vars {
            match value {
                // SAFETY: `self._lock` serialises every env mutation.
                Some(v) => unsafe { std::env::set_var(name, v) },
                // SAFETY: `self._lock` serialises every env mutation.
                None => unsafe { std::env::remove_var(name) },
            }
        }
    }
}

/// Take the binary-wide env lock, point the display check at a dummy display,
/// the user config dirs at a scratch tree and the cwd at a scratch project,
/// and return the guard that restores them and holds the lock (a test must
/// not take it again).
///
/// `run_gui` works on the process cwd - the crate directory under nextest -
/// where it builds the code index and `Config::load()` writes its first-run
/// default `.codemason/codemason.json`; the scratch project keeps both out of
/// the repository (AGENTS.md "Test Layout").
///
/// The scratch project's config turns the code index off. The scratch tree
/// sits inside the repository, so the launch's project root is the repository
/// itself: with the index on, startup indexed the whole checkout into its
/// `.codemason/codeindex` on a detached `codeindex-init-reindex` thread that
/// was still writing SQLite and tantivy files when the test process exited,
/// which on Windows ended the passed test with `0xc0000409`.
fn scratch_env(tag: &str) -> EnvRestore {
    let lock = crate::global_env_lock();
    let scratch = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(format!("gui-startup-{tag}-{}", std::process::id()));
    let project = scratch.join("project");
    std::fs::create_dir_all(project.join(".codemason")).expect("scratch project");
    std::fs::write(
        project.join(".codemason/codemason.json"),
        r#"{ "code_index": { "enabled": false } }"#,
    )
    .expect("scratch project config");
    let names = [
        "DISPLAY",
        "XDG_CONFIG_HOME",
        "HOME",
        "OLLAMA_CLOUD_API_KEY",
        "OLLAMA_API_KEY",
    ];
    let restore = EnvRestore {
        vars: names.iter().map(|n| (*n, std::env::var_os(n))).collect(),
        cwd: std::env::current_dir().ok(),
        _lock: lock,
    };
    std::env::set_current_dir(&project).expect("enter scratch project");
    // SAFETY: `restore` holds the env lock.
    unsafe {
        std::env::set_var("DISPLAY", ":99");
        std::env::set_var("XDG_CONFIG_HOME", scratch.join("config"));
        std::env::set_var("HOME", scratch.join("home"));
        // No test sends a key of the machine it runs on.
        std::env::remove_var("OLLAMA_CLOUD_API_KEY");
        std::env::remove_var("OLLAMA_API_KEY");
    }
    restore
}

/// Run `run_gui` with `startup` against a stand-in host, returning the
/// focused session id of the App the host received and the id of a session
/// that was stored before launch.
async fn launched_session(
    startup: impl FnOnce(&str) -> StartupSession,
) -> (Option<String>, String) {
    let ((focused, _), stored) = Box::pin(launched_with(startup, |_| None::<()>)).await;
    (focused, stored)
}

/// [`launched_session`], also returning what `inspect` read from the launch
/// the host received (before the window would be built from it).
async fn launched_with<T: Send + 'static>(
    startup: impl FnOnce(&str) -> StartupSession,
    inspect: impl FnMut(&mut codemason_gui::GuiLaunch) -> Option<T> + Send + 'static,
) -> ((Option<String>, Option<T>), String) {
    launched_from(startup, None, None, None, inspect).await
}

/// [`launched_with`] with the config jobs `scheduled` of a `--config` file, and
/// the source of the list prices. Without one no price is downloaded, and without
/// an `ollama_account_url` `/cost` asks nobody about an account.
async fn launched_from<T: Send + 'static>(
    startup: impl FnOnce(&str) -> StartupSession,
    scheduled: Option<codemason_config::ScheduledConfig>,
    price_source: Option<RefreshSource>,
    ollama_account_url: Option<String>,
    mut inspect: impl FnMut(&mut codemason_gui::GuiLaunch) -> Option<T> + Send + 'static,
) -> ((Option<String>, Option<T>), String) {
    let seed = support::make_app();
    let stored = seed
        .session_processor
        .session_manager
        .create_session(std::env::current_dir().expect("cwd"))
        .expect("create session")
        .id;
    let agent = codemason_agent::agent::resolve_agent("general", &Default::default())
        .expect("resolve general agent");

    let (launcher, host) = main_thread_channel();
    let host_thread = std::thread::spawn(move || {
        let mut focused = None;
        let mut inspected = None;
        let mut indexed = false;
        host.serve_with(|mut launch| {
            focused = Some(launch.app.session.session_id.clone());
            inspected = inspect(&mut launch);
            // An opened code index starts a detached full reindex that no
            // drop stops or joins; it must not be running when the test
            // process exits (see `scratch_env`).
            let runtime = launch.runtime.clone();
            runtime.block_on(launch.app.await_code_index_startup());
            indexed = launch.app.code_index.is_some();
            Ok(())
        });
        ((focused.flatten(), inspected), indexed)
    });

    let (_log_tx, log_rx) = codemason_app_core::log_channel::tui_log_channel(4);
    let result = Box::pin(run_gui(GuiOptions {
        event_bus: Arc::clone(&seed.event_bus),
        storage: Arc::clone(&seed.storage),
        provider_registry: Arc::clone(&seed.provider_registry),
        session_processor: Arc::clone(&seed.session_processor),
        agent: Arc::unwrap_or_clone(agent),
        show_log: false,
        startup: startup(&stored),
        log_rx,
        db_path: PathBuf::new(),
        desk: Default::default(),
        config_paths: Vec::new(),
        scheduled,
        price_source,
        ollama_account_url,
        timings: StartupTimings::new(),
        launcher,
    }))
    .await;
    assert!(result.is_ok(), "run_gui: {result:?}");
    let (launched, indexed) = host_thread.join().expect("host thread");
    assert!(!indexed, "the scratch launch opened a code index");
    (launched, stored)
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_resume_focuses_the_requested_session() {
    let _env = scratch_env("resume");

    let (focused, stored) = Box::pin(launched_session(|id| {
        StartupSession::Resume(id.to_string())
    }))
    .await;

    assert_eq!(focused.as_deref(), Some(stored.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_new_starts_a_fresh_session() {
    let _env = scratch_env("new");

    let (focused, stored) = Box::pin(launched_session(|_| StartupSession::New)).await;

    let focused = focused.expect("a fresh session is focused");
    assert_ne!(focused, stored, "--new must not reuse a stored session");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_startup_notice_reaches_the_gui_receiver() {
    let _env = scratch_env("notice");

    // A fresh session is created during startup, before the window exists;
    // the receiver the launch carries must already hold its `SessionCreated`
    // event.
    let ((focused, notice), _stored) = Box::pin(launched_with(
        |_| StartupSession::New,
        |launch| loop {
            match launch.events.blocking_recv() {
                Ok(codemason_agent::event::Event::SessionCreated { session_id, .. }) => {
                    break Some(session_id);
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break None,
            }
        },
    ))
    .await;

    let focused = focused.expect("a fresh session is focused");
    assert_eq!(notice.as_deref(), Some(focused.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_lists_the_jobs_of_an_explicit_config() {
    let _env = scratch_env("jobs");
    let block = r#"{ "jobs": [
        { "id": "from-file", "prompt": "p", "trigger": { "kind": "webhook" } }
    ] }"#;
    let mut scheduled: codemason_config::ScheduledConfig =
        serde_json::from_str(block).expect("block");
    scheduled.file = Some(PathBuf::from("/given/custom.json"));

    let ((_, seen), _) = Box::pin(launched_from(
        |_| StartupSession::New,
        Some(scheduled),
        None,
        None,
        |launch| {
            let jobs = launch.app.scheduled_jobs().expect("jobs");
            let ids: Vec<String> = jobs.iter().map(|job| job.id().to_string()).collect();
            Some((ids, launch.app.scheduled_config_place()))
        },
    ))
    .await;

    let expected = (
        vec!["from-file".to_string()],
        "`/given/custom.json`".to_string(),
    );
    assert_eq!(seen, Some(expected));
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_refreshes_prices_from_the_given_source() {
    let _env = scratch_env("prices");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let source = RefreshSource {
        url: format!("http://{}/", listener.local_addr().expect("address")),
        ..RefreshSource::default()
    };

    let ((_, refreshes), _) = Box::pin(launched_from(
        |_| StartupSession::New,
        None,
        Some(source),
        None,
        |launch| Some(launch.app.price_refresh.is_some()),
    ))
    .await;
    assert_eq!(refreshes, Some(true));
    let patience = std::time::Duration::from_secs(10);
    let connection = tokio::time::timeout(patience, listener.accept()).await;
    assert!(connection.is_ok(), "no download");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock pins DISPLAY/HOME for the whole launch
async fn test_run_gui_asks_the_given_server_about_the_ollama_account() {
    let _env = scratch_env("account");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("address"));

    let ((_, asks), _) = Box::pin(launched_from(
        |_| StartupSession::New,
        None,
        None,
        Some(url),
        |launch| {
            let app = &mut launch.app;
            let session = app.session.session_id.clone().expect("a session");
            let used = CostPart {
                provider_id: "ollama_cloud".to_string(),
                requests: 1,
                ..CostPart::default()
            };
            let stored = app.storage.create_cost_parts(&session, &[used]);
            stored.expect("store the cost");
            let key = app.storage.set_provider_auth("ollama_cloud", "not-a-key");
            key.expect("store the key");
            launch.runtime.block_on(app.execute_slash_command("/cost"));
            Some(app.ollama_account_pending())
        },
    ))
    .await;
    assert_eq!(asks, Some(true));
    let patience = std::time::Duration::from_secs(10);
    let connection = tokio::time::timeout(patience, listener.accept()).await;
    assert!(connection.is_ok(), "no request");
}

//! Where the Auto-fix panel's read runs.
//!
//! The pane's rows come from queries on the connection the watcher and every
//! other window write through, and a write holding that lock parks the reader
//! for as long as the storage busy timeout. So `App::refresh_autofix_panel`
//! only starts the read and applies a finished one; the queries run on a
//! worker thread. These tests state that with the storage's read hook, which
//! names the thread that reached `Storage::autofix_bindings`.
//!
//! The hook is process-wide, so each test that installs one clears it again
//! when it ends (`cargo nextest` gives every test its own process; the guard
//! keeps them independent under `cargo test` too).

use std::sync::{Arc, Mutex};

use codemason_app_core::app::App;
use codemason_storage::{SessionRequest, set_autofix_bindings_read_hook};

#[path = "support/mod.rs"]
mod support;

/// Every thread that read the Auto-fix bindings while a test watched.
type Reads = Arc<Mutex<Vec<std::thread::ThreadId>>>;

/// The storage read hook, uninstalled when it goes out of scope.
struct ReadHook;

impl ReadHook {
    /// Record the id of every thread that reads the Auto-fix bindings.
    fn install(reads: &Reads) -> Self {
        let reads = Arc::clone(reads);
        set_autofix_bindings_read_hook(Some(Arc::new(move || {
            reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(std::thread::current().id());
        })));
        Self
    }
}

impl Drop for ReadHook {
    fn drop(&mut self) {
        set_autofix_bindings_read_hook(None);
    }
}

/// An `App` watching one open GitHub request.
fn app_watching_one_request() -> App {
    let app = support::make_app();
    app.storage
        .create_session("s-read", "/nonexistent/autofix-read")
        .expect("session");
    app.storage
        .set_session_request(&SessionRequest {
            session_id: "s-read".to_string(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "acme/app".to_string(),
            number: 7,
            title: "Fix the thing".to_string(),
            web_url: "https://github.com/acme/app/pull/7".to_string(),
            head_branch: "fix".to_string(),
            state: "open".to_string(),
        })
        .expect("bind");
    app.storage.set_session_autofix("s-read", true).expect("on");
    app
}

#[test]
fn test_autofix_panel_refresh_does_not_query_on_the_calling_thread() {
    // D-01: the refresh ran `autofix_bindings`, the heartbeat and one attempt
    // query per request on the thread that called it, which is the GUI's draw
    // thread and the TUI's loop. A contended write would freeze the window for
    // the 30 s busy timeout.
    let mut app = app_watching_one_request();
    let reads: Reads = Arc::new(Mutex::new(Vec::new()));
    let _hook = ReadHook::install(&reads);

    app.refresh_autofix_panel();

    assert!(
        app.autofix_panel.rows.is_empty(),
        "the refresh filled the pane itself instead of starting a read"
    );
    assert!(
        app.autofix_panel_reading(),
        "the refresh returned with no read in flight: it made the read itself"
    );

    support::wait_for_autofix_panel_read(&mut app);

    assert_eq!(app.autofix_panel.rows.len(), 1, "the read landed");
    let threads = reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(threads.len(), 1, "one refresh, one read of the bindings");
    assert_ne!(
        threads[0],
        std::thread::current().id(),
        "the bindings were read on the thread that called refresh_autofix_panel"
    );
}

#[test]
fn test_autofix_panel_reading_counts_as_pending_work() {
    // A landed read is applied by the housekeeping pass, and nothing wakes the
    // window for it. Without this the pane would draw the state from before the
    // read until the window happened to wake for something else.
    let mut app = app_watching_one_request();
    let reads: Reads = Arc::new(Mutex::new(Vec::new()));
    let _hook = ReadHook::install(&reads);
    assert!(
        !app.has_pending_work(),
        "the fixture starts with nothing outstanding"
    );

    app.refresh_autofix_panel();

    assert!(
        app.has_pending_work(),
        "the window would sleep on a read it has not applied"
    );

    support::wait_for_autofix_panel_read(&mut app);

    assert!(
        !app.has_pending_work(),
        "the read is applied, so the window may sleep again: {} rows",
        app.autofix_panel.rows.len()
    );
}

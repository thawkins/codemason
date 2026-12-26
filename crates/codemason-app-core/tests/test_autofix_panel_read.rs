//! Where the Auto-fix panel's read runs.
//!
//! The pane's rows come from queries on the connection the watcher and every
//! other window write through, and a write holding that lock parks the reader
//! for as long as the storage busy timeout. So `App::refresh_autofix_panel`
//! only starts the read and applies a finished one; the queries run on a
//! worker thread. These tests state that with the storage's read hook, which
//! names the thread that reached `Storage::autofix_bindings`.
//!
//! The hook belongs to the `Storage` the read goes through, so a test installs
//! it on the app's own database: a database in another test that runs alongside
//! this one neither records these reads nor clears the hook out from under it.

use std::sync::{Arc, Mutex};

use codemason_app_core::app::App;
use codemason_storage::{SessionRequest, Storage};

#[path = "support/mod.rs"]
mod support;

/// Every thread that read the Auto-fix bindings while a test watched.
type Reads = Arc<Mutex<Vec<std::thread::ThreadId>>>;

/// The storage read hook, uninstalled when it goes out of scope.
struct ReadHook(Arc<Storage>);

impl ReadHook {
    /// Record the id of every thread that reads `storage`'s Auto-fix bindings.
    fn install(storage: &Arc<Storage>, reads: &Reads) -> Self {
        let reads = Arc::clone(reads);
        storage.set_autofix_bindings_read_hook(Some(Arc::new(move || {
            reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(std::thread::current().id());
        })));
        Self(Arc::clone(storage))
    }
}

impl Drop for ReadHook {
    fn drop(&mut self) {
        self.0.set_autofix_bindings_read_hook(None);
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
    let _hook = ReadHook::install(&app.storage, &reads);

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

/// A read that found the request, and lands after it was removed, does not bring
/// its card back.
#[test]
fn test_autofix_panel_read_from_before_a_removal_is_dropped() {
    let mut app = app_watching_one_request();
    app.refresh_autofix_panel();
    support::wait_for_autofix_panel_read(&mut app);
    assert_eq!(app.autofix_panel.rows.len(), 1);

    // The worker has read the bindings, but not left them yet.
    let watcher = app.autofix_panel.watcher.clone();
    let read = codemason_app_core::autofix_panel::read_panel(&app.storage, watcher);
    let slot = Arc::clone(&app.autofix_panel_read);
    app.remove_autofix_binding("s-read", None).expect("remove");
    assert!(app.autofix_panel.rows.is_empty(), "its card goes at once");
    *slot.lock().expect("slot") = Some(read);
    drop(slot);

    app.refresh_autofix_panel();
    assert!(app.autofix_panel.rows.is_empty(), "its card is back");
    support::wait_for_autofix_panel_read(&mut app);
    assert!(app.autofix_panel.rows.is_empty(), "the next read is newer");
}

#[test]
fn test_autofix_panel_hidden_is_read_at_the_slower_status_cadence() {
    // The read ran every two seconds for the life of the app, panel shown or
    // not. Hidden, only the status bar needs it, and a slower cadence serves
    // that; shown, the pane keeps its two-second refresh.
    let mut app = app_watching_one_request();
    let three_seconds_ago = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(3))
        .expect("the clock is past three seconds");

    assert!(!app.show_autofix_panel);
    app.autofix_panel_read_at = Some(three_seconds_ago);
    app.refresh_autofix_panel();
    assert!(
        !app.autofix_panel_reading(),
        "a hidden panel is not re-read after two seconds"
    );

    app.show_autofix_panel = true;
    app.refresh_autofix_panel();
    assert!(
        app.autofix_panel_reading(),
        "a shown panel is re-read after two seconds"
    );
    support::wait_for_autofix_panel_read(&mut app);
}

#[test]
fn test_autofix_panel_reading_counts_as_pending_work() {
    // A landed read is applied by the housekeeping pass, and nothing wakes the
    // window for it. Without this the pane would draw the state from before the
    // read until the window happened to wake for something else.
    let mut app = app_watching_one_request();
    let reads: Reads = Arc::new(Mutex::new(Vec::new()));
    let _hook = ReadHook::install(&app.storage, &reads);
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

#[test]
fn test_autofix_panel_read_marks_an_unreadable_history_instead_of_an_empty_one() {
    // A wake-up read that failed was drawn as "No wake-ups yet", and a count
    // that failed as zero attempts: facts the panel did not have. The row now
    // says its history could not be read.
    use codemason_app_core::autofix_panel::{
        AutofixWatcherView, HISTORY_UNREADABLE, NO_WAKEUPS, read_panel,
    };
    let app = app_watching_one_request();
    app.storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("DROP TABLE autofix_events;")
        .expect("drop the wake-up history");

    let read = read_panel(&app.storage, AutofixWatcherView::default());
    assert_eq!(read.view.rows.len(), 1, "the binding itself was read");
    assert!(read.view.rows[0].history_unreadable);
    let lines = read.view.text_lines(chrono::Utc::now());
    assert!(lines.iter().any(|l| l == HISTORY_UNREADABLE), "{lines:?}");
    assert!(!lines.iter().any(|l| l == NO_WAKEUPS), "{lines:?}");
}

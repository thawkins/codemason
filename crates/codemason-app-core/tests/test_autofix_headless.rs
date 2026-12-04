//! The Auto-fix watcher exists wherever a session does, not only under the GUI.
//!
//! `cdmn serve` and `cdmn run` build no [`App`], so the GUI's own start path
//! (`App::start_autofix_watcher`, reached only from `open_startup_session`)
//! never ran there: Auto-fix did not poll at all headless, in a product whose
//! documentation says a bound request is watched. `start_headless_autofix` is
//! the entry point those front ends call instead.

use std::sync::Arc;

use codemason_agent::autofix::WatcherHeartbeat;
use codemason_agent::event::EventBus;
use codemason_app_core::app::start_headless_autofix;
use codemason_storage::Storage;

/// A storage with no bindings, so the watcher's poll needs no forge.
fn storage() -> Arc<Storage> {
    Arc::new(Storage::open_in_memory().expect("storage"))
}

#[tokio::test]
async fn test_headless_autofix_starts_a_watcher_that_records_a_heartbeat() {
    // The heartbeat is how every other surface (the `autofix_status` tool, the
    // Auto-fix pane, `/autofix status`) learns a watcher is running. A
    // headless front end that starts one must publish it just as the GUI does.
    let storage = storage();
    let handles = start_headless_autofix(
        Arc::clone(&storage),
        Arc::new(EventBus::default()),
        &codemason_config::Config::default(),
    )
    .expect("an async runtime is present, so the watcher starts");

    // The loop polls before it first waits, so a heartbeat appears without
    // waiting out a poll interval. Spin on it rather than sleeping a fixed
    // time: the assertion is "it happens", not "it happens within 50 ms".
    let mut beat = None;
    for _ in 0..200 {
        beat = WatcherHeartbeat::load(&storage);
        if beat.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let beat = beat.expect("the headless watcher stored a heartbeat");
    assert_eq!(beat.pid, std::process::id());
    assert_eq!(
        beat.watched, 0,
        "no session is bound, so the poll watches nothing"
    );
    assert!(
        beat.is_live(chrono::Utc::now()),
        "and it reads as running, which is what autofix_status reports"
    );
    assert!(
        !handles.polling.load(std::sync::atomic::Ordering::SeqCst),
        "the first tick has finished"
    );

    // The wake handle is the one `/autofix on` and Check now use; a notify
    // must not panic or be lost in a way the caller can observe.
    handles.wake.notify_one();
}

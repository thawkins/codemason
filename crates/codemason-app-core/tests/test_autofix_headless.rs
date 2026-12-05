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

#[path = "support/mod.rs"]
mod support;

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

/// A wake-up is a turn only for the request its session is bound to now.
///
/// The watcher records an item as reported the moment it publishes it, so a
/// wake-up that reaches nobody is lost rather than retried later. Starting a
/// watcher without consuming its wake-ups therefore suppresses the very item it
/// found, which is why the consumer exists; and the consumer has to re-check the
/// binding, because the poll computed the wake-up against a binding that a
/// background bind, `/autofix bind` or an unbind can have replaced since.
#[tokio::test]
async fn test_headless_autofix_consumer_refuses_a_wakeup_for_another_request() {
    let app = support::make_app();
    let storage = Arc::clone(&app.storage);
    app.storage
        .create_session("s-bound", "/nonexistent/autofix-headless")
        .expect("session");
    app.storage
        .set_session_request(&codemason_storage::SessionRequest {
            session_id: "s-bound".to_string(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "acme/app".to_string(),
            number: 12,
            title: "Add menu".to_string(),
            web_url: "https://github.com/acme/app/pull/12".to_string(),
            head_branch: "menu".to_string(),
            state: "open".to_string(),
        })
        .expect("bind");
    app.storage
        .set_session_autofix("s-bound", true)
        .expect("on");

    let handles = start_headless_autofix(
        Arc::clone(&storage),
        Arc::clone(&app.event_bus),
        &codemason_config::Config::default(),
    )
    .expect("an async runtime is present, so the watcher starts");
    let consumer = handles.spawn_consumer(Arc::clone(&app.session_processor));

    // The session is bound to #12; this wake-up was computed for #7, as a poll
    // that ran before the rebinding would have computed it.
    app.event_bus
        .publish(codemason_agent::event::Event::AutofixTrigger {
            session_id: "s-bound".to_string(),
            kind: "ci".to_string(),
            summary: "PR #7 CI failed".to_string(),
            prompt: "Fix the CI of PR #7.".to_string(),
            request: codemason_agent::event::RequestIdentity {
                forge: "github".to_string(),
                host: "github.com".to_string(),
                repo: "acme/app".to_string(),
                number: 7,
            },
        });

    let unfinished = consumer.drain(std::time::Duration::from_secs(10)).await;
    assert_eq!(unfinished, 0, "the wake-up was taken and settled");
    assert_eq!(
        consumer.turns_started(),
        0,
        "another request's wake-up started a turn in this session"
    );

    // The control: the binding the session *does* hold is admitted, so the
    // assertion above is the binding check refusing #7 rather than a consumer
    // that starts nothing at all. Only the admission is waited for - the counter
    // rises before the turn runs, so this does not wait out the provider call the
    // turn then makes with nothing configured.
    app.event_bus
        .publish(codemason_agent::event::Event::AutofixTrigger {
            session_id: "s-bound".to_string(),
            kind: "ci".to_string(),
            summary: "PR #12 CI failed".to_string(),
            prompt: "Fix the CI of PR #12.".to_string(),
            request: codemason_agent::event::RequestIdentity {
                forge: "github".to_string(),
                host: "github.com".to_string(),
                repo: "acme/app".to_string(),
                number: 12,
            },
        });

    let mut started = 0;
    for _ in 0..500 {
        started = consumer.turns_started();
        if started == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        started, 1,
        "the bound request's wake-up must start its turn"
    );
}

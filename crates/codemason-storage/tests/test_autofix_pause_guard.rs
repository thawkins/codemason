//! The attempt-cap pause lands only on the binding the watcher polled
//! (deep-refactor audit 2026-12-05, AF-02). It used to pause by session id
//! after an unguarded read: a rebind during the poll paused the new binding,
//! an `/autofix off` mid-poll still got a pause, and two processes both paused
//! and both announced it.

use codemason_storage::{SessionRequest, Storage};

fn request(number: u64) -> SessionRequest {
    SessionRequest {
        session_id: "s".to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number,
        title: format!("PR {number}"),
        web_url: format!("https://github.com/o/r/pull/{number}"),
        head_branch: format!("b{number}"),
        state: "open".to_string(),
    }
}

fn watched(number: u64) -> Storage {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/pause-guard")
        .expect("session");
    storage
        .bind_session_request_watched(&request(number))
        .expect("bind");
    storage
}

fn paused(storage: &Storage) -> bool {
    storage
        .session_autofix("s")
        .expect("state")
        .expect("bound")
        .paused
}

#[test]
fn test_autofix_pause_guard_pauses_the_polled_binding_once() {
    let storage = watched(7);
    assert!(
        storage
            .pause_autofix_if_current(&request(7))
            .expect("pause")
    );
    assert!(paused(&storage));
    assert!(
        !storage
            .pause_autofix_if_current(&request(7))
            .expect("again"),
        "a second process must not pause (and announce) it again"
    );
}

#[test]
fn test_autofix_pause_guard_ignores_a_rebound_session() {
    let storage = watched(7);
    storage
        .bind_session_request_watched(&request(8))
        .expect("rebind");
    assert!(
        !storage
            .pause_autofix_if_current(&request(7))
            .expect("pause")
    );
    assert!(!paused(&storage), "the new binding was paused");
}

#[test]
fn test_autofix_pause_guard_ignores_autofix_turned_off() {
    let storage = watched(7);
    storage.set_session_autofix("s", false).expect("off");
    assert!(
        !storage
            .pause_autofix_if_current(&request(7))
            .expect("pause")
    );
    assert!(!paused(&storage));
}

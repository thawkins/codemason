//! The attempt-cap pause lands only on the binding the watcher polled, and
//! only while it is still at the cap (deep-refactor audit 2026-12-05, AF-02,
//! and the #178 review). It used to pause by session id after an unguarded
//! read: a rebind during the poll paused the new binding, an `/autofix off`
//! mid-poll still got a pause, two processes both paused and both announced
//! it, and an `/autofix on` from another process (which restarts the count)
//! was paused at once with a stale count.

use codemason_storage::{DedupScope, SessionRequest, Storage};

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CAP: u32 = 3;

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

/// A watched binding to PR `number` that has had `CAP` CI wake-ups at `SHA`.
fn capped(number: u64) -> Storage {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/pause-guard")
        .expect("session");
    storage
        .bind_session_request_watched(&request(number))
        .expect("bind");
    for attempt in 0..CAP {
        // Attempts are counted by distinct record time.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let recorded = storage
            .record_autofix_wakeup(
                &request(number),
                SHA,
                "ci",
                &[format!("check:{attempt}")],
                "CI failed",
                DedupScope::HeadCommit,
            )
            .expect("record");
        assert_eq!(recorded.len(), 1);
    }
    assert_eq!(
        storage.autofix_attempts("s", SHA, "ci").expect("count"),
        CAP
    );
    storage
}

fn pause(storage: &Storage, number: u64) -> Option<u32> {
    storage
        .pause_autofix_if_current(&request(number), SHA, "ci", CAP, u32::MAX)
        .expect("pause")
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
    let storage = capped(7);
    assert_eq!(pause(&storage, 7), Some(CAP), "paused at the recounted cap");
    assert!(paused(&storage));
    assert_eq!(
        pause(&storage, 7),
        None,
        "a second process must not pause (and announce) it again"
    );
}

#[test]
fn test_autofix_pause_guard_ignores_a_rebound_session() {
    let storage = capped(7);
    storage
        .bind_session_request_watched(&request(8))
        .expect("rebind");
    assert_eq!(pause(&storage, 7), None);
    assert!(!paused(&storage), "the new binding was paused");
}

#[test]
fn test_autofix_pause_guard_ignores_autofix_turned_off() {
    let storage = capped(7);
    storage.set_session_autofix("s", false).expect("off");
    assert_eq!(pause(&storage, 7), None);
    assert!(!paused(&storage));
}

#[test]
fn test_autofix_pause_guard_recounts_after_autofix_is_turned_back_on() {
    // The #178 review's race: the watcher read the capped count, then another
    // process ran `/autofix on`, which restarts the count. The binding is
    // still current, so only a recount inside the pause stops a stale pause.
    let storage = capped(7);
    std::thread::sleep(std::time::Duration::from_millis(2));
    storage.set_session_autofix("s", true).expect("on again");
    assert_eq!(storage.autofix_attempts("s", SHA, "ci").expect("count"), 0);
    assert_eq!(pause(&storage, 7), None);
    assert!(!paused(&storage), "a resumed session was paused at once");
}

#[test]
fn test_autofix_pause_guard_budgeted_record_refuses_a_request_at_its_total_cap() {
    // The total cap is read by the watcher before it records; two watchers
    // that both read "one left" would both record without the check repeated
    // inside the recording transaction, and the request would overshoot.
    let storage = capped(1);
    assert_eq!(storage.autofix_total_attempts("s").expect("total"), CAP);
    let recorded = storage
        .record_autofix_wakeup_within_budget(
            &request(1),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "ci",
            &["check:new".to_string()],
            "CI failed",
            DedupScope::HeadCommit,
            CAP,
        )
        .expect("record");
    assert!(recorded.is_empty(), "a request at its cap records nothing");
    assert_eq!(storage.autofix_total_attempts("s").expect("total"), CAP);

    let recorded = storage
        .record_autofix_wakeup_within_budget(
            &request(1),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "ci",
            &["check:new".to_string()],
            "CI failed",
            DedupScope::HeadCommit,
            CAP + 1,
        )
        .expect("record");
    assert_eq!(recorded.len(), 1, "a request under its cap records");
}

#[test]
fn test_autofix_pause_guard_history_prune_keeps_the_wake_ups_the_total_cap_counts() {
    // The startup prune deletes old per-commit events. The ones recorded since
    // Auto-fix was last turned on are what the total cap counts, so pruning
    // them would hand a looping request a fresh budget on the next restart.
    let storage = capped(1);
    assert_eq!(storage.autofix_total_attempts("s").expect("total"), CAP);
    storage
        .prune_autofix_history(chrono::Duration::zero(), 0)
        .expect("prune");
    assert_eq!(storage.autofix_total_attempts("s").expect("total"), CAP);
}

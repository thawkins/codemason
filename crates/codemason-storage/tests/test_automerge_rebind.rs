//! Auto-merge is armed on one request, not on a session (deep-refactor audit
//! 2026-12-05, AF-01). A rebind to a different request must disarm it, so a
//! request the agent opens later is never merged without the user arming it.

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

fn armed_storage() -> Storage {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/automerge")
        .expect("session");
    storage.set_session_request(&request(7)).expect("bind 7");
    storage.set_session_automerge("s", true).expect("arm");
    assert!(storage.automerge_armed(&request(7)).expect("armed 7"));
    storage
}

#[test]
fn test_automerge_rebind_to_another_request_disarms() {
    let storage = armed_storage();
    storage.set_session_request(&request(8)).expect("bind 8");
    assert!(
        !storage.automerge_armed(&request(8)).expect("armed 8"),
        "Auto-merge carried over from PR 7 to PR 8"
    );
}

#[test]
fn test_automerge_watched_bind_of_new_request_disarms() {
    // `autofix_add` binds with Auto-fix forced on; that must not arm a merge.
    let storage = armed_storage();
    storage
        .bind_session_request_watched(&request(9))
        .expect("bind 9");
    assert!(!storage.automerge_armed(&request(9)).expect("armed 9"));
}

#[test]
fn test_automerge_rebind_of_same_request_stays_armed() {
    let storage = armed_storage();
    let mut refreshed = request(7);
    refreshed.title = "PR 7 (retitled)".to_string();
    storage.set_session_request(&refreshed).expect("rebind 7");
    assert!(storage.automerge_armed(&refreshed).expect("armed 7"));
}

//! The loops that are not over (`session_loops`): stored, paused, claimed by one
//! process only, and paused by others once their own process is silent.

use codemason_storage::storage::{LoopCounts, LoopRunState, RunOwner, SavedLoop, Storage};

const NOW: i64 = 1_800_000_000_000;

/// The owner `token` at `now_ms`; others are gone after 60 silent seconds.
fn owner(token: &str, now_ms: i64) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms,
        stale_before_ms: now_ms - 60_000,
    }
}

fn a_loop(session_id: &str) -> SavedLoop {
    SavedLoop {
        session_id: session_id.to_string(),
        spec: r#"{"goal":"tidy"}"#.to_string(),
        state: LoopRunState::Running,
        steps: 0,
        tokens: 0,
        goal_checks: 0,
        pause_reason: None,
        last_check: None,
        started_at: 1_700_000_000,
        changed_at: 1_700_000_000,
    }
}

const COUNTS: LoopCounts = LoopCounts {
    steps: 41,
    tokens: 182_000,
    goal_checks: 2,
};

/// Two connections to one file, as two processes have, with the session `s`.
fn two() -> (tempfile::TempDir, Storage, Storage) {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("codemason.db");
    let first = Storage::open(&path).expect("open");
    first.create_session("s", "/nonexistent/p").expect("s");
    let second = Storage::open(&path).expect("open again");
    (dir, first, second)
}

fn only(storage: &Storage) -> SavedLoop {
    let mut loops = storage.saved_loops().expect("loops");
    assert_eq!(loops.len(), 1);
    loops.remove(0)
}

#[test]
fn test_loop_round_trip() {
    let (_dir, storage, other) = two();
    let run = a_loop("s");
    assert!(storage.begin_loop(&run, owner("me", NOW)).expect("begin"));
    assert_eq!(only(&other), run);

    let saved = storage.save_loop_counts("s", "me", COUNTS, Some("3 tests fail"));
    assert!(saved.expect("save"));
    // Without a new check the last one stays.
    assert!(
        storage
            .save_loop_counts("s", "me", COUNTS, None)
            .expect("save")
    );
    assert!(
        storage
            .pause_loop("s", "me", "paused by you")
            .expect("pause")
    );

    let paused = only(&other);
    assert!(
        paused.changed_at > run.changed_at,
        "since when it is paused"
    );
    let expected = SavedLoop {
        state: LoopRunState::Paused,
        steps: 41,
        tokens: 182_000,
        goal_checks: 2,
        pause_reason: Some("paused by you".to_string()),
        last_check: Some("3 tests fail".to_string()),
        changed_at: paused.changed_at,
        ..run
    };
    assert_eq!(paused, expected);
}

#[test]
fn test_claim_paused_loop_once() {
    let (_dir, first, second) = two();
    first
        .begin_loop(&a_loop("s"), owner("a", NOW))
        .expect("begin");
    first
        .save_loop_counts("s", "a", COUNTS, None)
        .expect("save");
    first.pause_loop("s", "a", "paused by you").expect("pause");

    let claimed = second
        .claim_paused_loop("s", owner("b", NOW))
        .expect("claim");
    let claimed = claimed.expect("the paused loop");
    assert_eq!(claimed.state, LoopRunState::Running);
    assert_eq!((claimed.steps, claimed.tokens), (41, 182_000));
    assert_eq!((claimed.goal_checks, &claimed.pause_reason), (0, &None));
    assert_eq!(only(&first), claimed);

    let again = first
        .claim_paused_loop("s", owner("a", NOW))
        .expect("claim");
    assert_eq!(again, None, "it runs");
    assert!(second.beat_loop("s", owner("b", NOW)).expect("beat"));
    assert!(second.end_loop("s", "b").expect("end"));
    assert_eq!(second.saved_loops().expect("loops"), []);
}

#[test]
fn test_running_loop_is_not_claimed() {
    let (_dir, first, second) = two();
    let claim = |now| {
        second
            .claim_paused_loop("s", owner("b", now))
            .expect("claim")
    };
    assert_eq!(claim(NOW), None, "there is none");
    first
        .begin_loop(&a_loop("s"), owner("a", NOW))
        .expect("begin");
    assert_eq!(claim(NOW), None);
}

#[test]
fn test_begin_refuses_a_second_loop() {
    let (_dir, first, second) = two();
    let begin = |storage: &Storage, token: &str| {
        let run = SavedLoop {
            spec: token.to_string(),
            ..a_loop("s")
        };
        storage.begin_loop(&run, owner(token, NOW)).expect("begin")
    };
    assert!(begin(&first, "a"));
    assert!(!begin(&second, "b"), "one runs");
    first.pause_loop("s", "a", "paused by you").expect("pause");
    assert!(!begin(&second, "b"), "one is paused");
    assert_eq!(only(&first).spec, "a");
}

#[test]
fn test_abandoned_loop_is_paused() {
    let (_dir, first, second) = two();
    first.create_session("t", "/nonexistent/p").expect("t");
    first
        .begin_loop(&a_loop("s"), owner("a", NOW - 61_000))
        .expect("begin");
    first
        .begin_loop(&a_loop("t"), owner("a", NOW - 59_000))
        .expect("begin");

    let pause = || second.pause_abandoned_loops(NOW - 60_000, "stopped unexpectedly");
    assert_eq!(pause().expect("pause"), 1);
    assert_eq!(pause().expect("pause"), 0, "once");
    let loops = second.saved_loops().expect("loops");
    let state = |id: &str| {
        loops
            .iter()
            .find(|run| run.session_id == id)
            .expect("a loop")
    };
    assert_eq!(state("s").state, LoopRunState::Paused);
    let reason = state("s").pause_reason.as_deref();
    assert_eq!(reason, Some("stopped unexpectedly"));
    assert_eq!(state("s").changed_at, (NOW - 61_000) / 1000, "last alive");
    assert_eq!(state("t").state, LoopRunState::Running);
}

#[test]
fn test_lost_owner_changes_nothing() {
    let (_dir, first, second) = two();
    first
        .begin_loop(&a_loop("s"), owner("a", NOW - 61_000))
        .expect("begin");
    let paused = second.pause_abandoned_loops(NOW - 60_000, "stopped unexpectedly");
    assert_eq!(paused.expect("pause"), 1);

    let check = || {
        let before = only(&second);
        assert!(
            !first
                .save_loop_counts("s", "a", COUNTS, Some("x"))
                .expect("save")
        );
        assert!(!first.beat_loop("s", owner("a", NOW)).expect("beat"));
        assert!(!first.pause_loop("s", "a", "mine").expect("pause"));
        assert!(!first.end_loop("s", "a").expect("end"));
        assert_eq!(only(&second), before);
    };
    check();
    second
        .claim_paused_loop("s", owner("b", NOW))
        .expect("claim");
    check();
}

#[test]
fn test_loop_follows_its_session() {
    let (_dir, storage, _other) = two();
    storage
        .begin_loop(&a_loop("s"), owner("a", NOW))
        .expect("begin");
    storage.fork_session("s", "copy", "copy").expect("fork");
    assert_eq!(only(&storage).session_id, "s", "a fork has none");
    storage.archive_session("s").expect("archive");
    assert_eq!(storage.saved_loops().expect("loops"), []);
    storage.unarchive_session("s").expect("unarchive");
    assert_eq!(only(&storage).session_id, "s");

    storage.delete_session("s").expect("delete");
    let rows: i64 = storage
        .conn_lock_for_test()
        .expect("lock")
        .query_row("SELECT count(*) FROM session_loops", [], |row| row.get(0))
        .expect("count");
    assert_eq!(rows, 0);
}

/// Every process sees the answer, and it goes with its session only.
#[test]
fn test_answered_loop_offer() {
    let (_dir, storage, other) = two();
    storage
        .fork_session("s", "copy", "copy")
        .expect("another session");
    assert_eq!(storage.answered_loop_offer("s").expect("read"), None);
    storage.set_loop_files("s", "record").expect("stored");
    storage.set_loop_files("copy", "record").expect("stored");
    let record = other.loop_files("s").expect("read");
    assert_eq!(record.as_deref(), Some("record"));
    let replace = |earlier| storage.replace_loop_files("s", earlier, "newer");
    assert!(
        !replace("another").expect("ok"),
        "another process was faster"
    );
    assert!(replace("record").expect("ok"));
    let record = other.loop_files("s").expect("read");
    assert_eq!(record.as_deref(), Some("newer"));
    storage.answer_loop_offer("s", "files-1").expect("stored");
    assert_eq!(other.loop_files("s").expect("read"), None);
    storage.answer_loop_offer("s", "files-2").expect("stored");
    storage
        .answer_loop_offer("copy", "files-3")
        .expect("stored");
    let of = |id: &str| other.answered_loop_offer(id).expect("read");
    assert_eq!(of("s").as_deref(), Some("files-2"));
    storage.set_loop_files("s", "record").expect("stored");
    storage.delete_session("s").expect("delete");
    assert_eq!(of("s"), None);
    assert_eq!(other.loop_files("s").expect("read"), None);
    assert_eq!(of("copy").as_deref(), Some("files-3"));
}

/// A version-33 database would never create the table, and then no session could
/// be deleted.
#[test]
fn test_a_version_33_database_gains_the_loops() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        storage.create_session("s", "/nonexistent/p").expect("s");
        let rewind = "DROP TABLE session_loops; \
             UPDATE settings SET value = '33' WHERE key = 'schema_version';";
        let guard = storage.conn_lock_for_test().expect("lock");
        guard.execute_batch(rewind).expect("rewind");
    }
    let storage = Storage::open(&path).expect("reopen");
    assert!(
        storage
            .begin_loop(&a_loop("s"), owner("a", NOW))
            .expect("begin")
    );
    storage.delete_session("s").expect("delete");
}

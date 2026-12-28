//! The record of deleted sessions (spec `k8sspec` section 7.7). Files on other
//! systems are deleted on its word, so it must hold no session that is not
//! deleted, and a database that never knew a session must not call it deleted.

use codemason_storage::storage::{SessionKind, SessionPresence, Storage};

/// The version before the record of deleted sessions.
const PRE_RECORD_VERSION: u32 = 29;

fn presence(storage: &Storage, id: &str) -> SessionPresence {
    let found = storage.session_presence(&[id.to_string()]).expect("look");
    found[id]
}

/// The ids on record.
fn recorded(storage: &Storage) -> Vec<String> {
    let conn = storage.conn_lock_for_test().expect("lock");
    let mut statement = conn
        .prepare("SELECT id FROM deleted_sessions ORDER BY id")
        .expect("prepare");
    let rows = statement.query_map([], |row| row.get(0)).expect("query");
    rows.collect::<Result<_, _>>().expect("rows")
}

#[test]
fn a_deleted_session_is_on_record_with_its_sub_agents() {
    let storage = Storage::open_in_memory().expect("open");
    let child = |id, parent| {
        storage
            .create_session_with(id, "/work", Some(parent), SessionKind::Subagent)
            .expect("create");
    };
    storage.create_session("lead", "/work").expect("create");
    child("kid", "lead");
    child("grandkid", "kid");
    storage.create_session("other", "/work").expect("create");

    let before = chrono::Utc::now();
    storage.delete_session("lead").expect("delete");
    storage.delete_session("never").expect("delete");

    for id in ["lead", "kid", "grandkid"] {
        assert_eq!(presence(&storage, id), SessionPresence::Deleted, "{id}");
    }
    assert_eq!(presence(&storage, "other"), SessionPresence::Open);
    assert_eq!(presence(&storage, "never"), SessionPresence::Unknown);
    let at: String = storage
        .conn_lock_for_test()
        .expect("lock")
        .query_row(
            "SELECT deleted_at FROM deleted_sessions WHERE id = 'lead'",
            [],
            |row| row.get(0),
        )
        .expect("time");
    let at: chrono::DateTime<chrono::Utc> = at.parse().expect("a time");
    assert!(at >= before && at <= chrono::Utc::now(), "{at}");
}

/// The session was put back from elsewhere. What is there counts.
#[test]
fn a_session_that_is_there_again_is_not_deleted() {
    let storage = Storage::open_in_memory().expect("open");
    let create = || storage.create_session("one", "/work").expect("create");
    create();
    storage.delete_session("one").expect("delete");
    create();
    assert_eq!(presence(&storage, "one"), SessionPresence::Open);
    storage.archive_session("one").expect("archive");
    assert_eq!(presence(&storage, "one"), SessionPresence::Archived);
    storage.delete_session("one").expect("delete again");
    assert_eq!(presence(&storage, "one"), SessionPresence::Deleted);
}

#[test]
fn a_delete_that_fails_half_way_records_nothing() {
    let storage = Storage::open_in_memory().expect("open");
    storage.create_session("one", "/work").expect("create");
    let run = |sql: &str| {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch(sql).expect("sql");
    };
    run("CREATE TRIGGER refuse BEFORE DELETE ON sessions
         BEGIN SELECT RAISE(ABORT, 'refused'); END;");
    storage.delete_session("one").expect_err("refused");
    assert_eq!(recorded(&storage), [""; 0]);
    assert_eq!(presence(&storage, "one"), SessionPresence::Open);

    run("DROP TRIGGER refuse;");
    storage.delete_session("one").expect("delete");
    assert_eq!(recorded(&storage), ["one"]);
}

/// A backup that is put back, or a second computer with a copy.
#[test]
fn a_copy_does_not_know_the_sessions_made_after_it() {
    let dir = crate::test_temp_dir().expect("scratch dir");
    let (file, copy) = (dir.path().join("a.db"), dir.path().join("b.db"));
    let storage = Storage::open(&file).expect("open");
    storage.create_session("before", "/work").expect("create");
    storage
        .conn_lock_for_test()
        .expect("lock")
        .execute("VACUUM INTO ?1", [copy.to_str().expect("path")])
        .expect("copy");
    storage.create_session("after", "/work").expect("create");
    storage.delete_session("before").expect("delete");

    let copy = Storage::open(&copy).expect("open the copy");
    assert_eq!(presence(&copy, "after"), SessionPresence::Unknown);
    assert_eq!(presence(&copy, "before"), SessionPresence::Open);
}

/// An older codemason leaves the table alone, writes its own version and records
/// no deletions. The sessions it deleted are unknown, which keeps their files.
#[test]
fn an_existing_database_gets_the_record() {
    let dir = crate::test_temp_dir().expect("scratch dir");
    let file = dir.path().join("codemason.db");
    let rewind = |drop: &str| {
        let storage = Storage::open(&file).expect("open");
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch(&format!(
            "{drop}
             UPDATE settings SET value = '{PRE_RECORD_VERSION}' WHERE key = 'schema_version';"
        ))
        .expect("rewind");
    };
    {
        let storage = Storage::open(&file).expect("open");
        for id in ["kept", "gone", "old-delete"] {
            storage.create_session(id, "/work").expect("create");
        }
    }
    rewind("DROP TABLE deleted_sessions; DELETE FROM sessions WHERE id = 'old-delete';");

    let storage = Storage::open(&file).expect("upgrade");
    assert_eq!(presence(&storage, "kept"), SessionPresence::Open);
    assert_eq!(presence(&storage, "old-delete"), SessionPresence::Unknown);
    storage.delete_session("gone").expect("delete");
    drop(storage);

    rewind("DELETE FROM sessions WHERE id = 'kept';");
    let storage = Storage::open(&file).expect("upgrade again");
    assert_eq!(presence(&storage, "gone"), SessionPresence::Deleted);
    assert_eq!(presence(&storage, "kept"), SessionPresence::Unknown);
}

/// The first start after an update removes the sessions of the old scheduler.
#[test]
fn the_removal_of_the_sessions_of_old_jobs_is_on_record() {
    let dir = crate::test_temp_dir().expect("scratch dir");
    let file = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&file).expect("open");
        storage.create_session("old", "/work").expect("create");
        storage.create_session("mine", "/work").expect("create");
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch(
            "UPDATE sessions SET kind = 'automation' WHERE id = 'old'; -- old-name-ok: a kind of an old database
             DROP TABLE deleted_sessions;
             UPDATE settings SET value = '28' WHERE key = 'schema_version';",
        )
        .expect("rewind");
    }
    let storage = Storage::open(&file).expect("upgrade");
    assert_eq!(presence(&storage, "old"), SessionPresence::Deleted);
    assert_eq!(presence(&storage, "mine"), SessionPresence::Open);
}

//! The upgrade to version 29 removes the run history of the scheduler that
//! came before the scheduled jobs, with the sessions of those runs, and leaves
//! every other session alone.

use std::collections::BTreeSet;

use codemason_storage::storage::{SessionKind, SessionSearchParams, Storage};
use codemason_types::message::Message;

/// The sessions the upgrade must keep, each with one message.
const KEPT: [(&str, Option<&str>, SessionKind); 8] = [
    ("mine", None, SessionKind::Interactive),
    ("mine-archived", None, SessionKind::Interactive),
    ("mine-child", Some("mine"), SessionKind::Subagent),
    ("mine-mate", Some("mine"), SessionKind::Teammate),
    ("mine-skill", Some("mine"), SessionKind::Skill),
    ("clock", None, SessionKind::Cron),
    ("clock-child", Some("clock"), SessionKind::Subagent),
    ("flow", None, SessionKind::Workflow),
];

/// The sessions of old runs: id, parent and stored kind.
const OLD: [(&str, Option<&str>, &str); 4] = [
    ("old", None, "automation"),
    ("old-child", Some("old"), "subagent"),
    ("old-grandchild", Some("old-child"), "subagent"),
    ("old-archived", None, "automation"),
];

/// Ids of the sessions with a message that matches `word`, archived ones too.
fn hits(storage: &Storage, word: &str) -> BTreeSet<String> {
    let params = SessionSearchParams {
        query: word.to_string(),
        limit: 50,
        include_tools: true,
        include_system: true,
        ..Default::default()
    };
    let found = storage.search_session_messages(&params).unwrap();
    found.into_iter().map(|hit| hit.session_id).collect()
}

/// The first column of every row of `sql`.
fn column(storage: &Storage, sql: &str) -> BTreeSet<String> {
    let guard = storage.conn_lock_for_test().unwrap();
    let mut statement = guard.prepare(sql).unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn kept_ids() -> BTreeSet<String> {
    KEPT.iter().map(|(id, ..)| (*id).to_string()).collect()
}

/// Asserts that only the kept sessions are left, whole and searchable.
fn assert_upgraded(storage: &Storage) {
    let tables = "SELECT name FROM sqlite_master WHERE name LIKE '%automation_runs%'";
    assert_eq!(column(storage, tables), BTreeSet::new());
    let runs = column(storage, "SELECT id FROM scheduled_runs");
    assert_eq!(runs, BTreeSet::new());

    for sql in [
        "SELECT id FROM sessions",
        "SELECT session_id FROM messages",
        "SELECT session_id FROM message_fts_keys",
    ] {
        assert_eq!(column(storage, sql), kept_ids(), "{sql}");
    }
    let indexed = storage.conn_lock_for_test().unwrap().query_row(
        "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'quokka OR wombat'",
        [],
        |row| row.get::<_, i64>(0),
    );
    assert_eq!(indexed.unwrap(), 8, "entries in the search index");
    assert_eq!(hits(storage, "quokka"), BTreeSet::new());
    assert!(hits(storage, "wombat").contains("mine"));

    for (id, parent, kind) in KEPT {
        let session = storage.get_session(id).unwrap().unwrap();
        assert_eq!(session.parent_id.as_deref(), parent, "{id}");
        assert_eq!(session.archived_at.is_some(), id == "mine-archived", "{id}");
        assert_eq!(storage.session_kind(id).unwrap(), Some(kind), "{id}");
        let messages = storage.get_messages(id).unwrap();
        assert_eq!(messages.len(), 1, "{id}");
        assert_eq!(messages[0].text_content(), format!("wombat {id}"));
    }
}

#[test]
fn the_upgrade_removes_old_runs_and_their_sessions() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).unwrap();
        // Old and kept sessions alternate, so that their rows do too.
        for step in 0..KEPT.len() {
            if let Some((id, parent, kind)) = OLD.get(step) {
                storage
                    .create_session_with(id, "/work", *parent, SessionKind::Subagent)
                    .unwrap();
                let guard = storage.conn_lock_for_test().unwrap();
                guard
                    .execute("UPDATE sessions SET kind = ?1 WHERE id = ?2", (kind, id))
                    .unwrap();
                drop(guard);
                storage
                    .create_message(&Message::user_text(*id, "quokka"))
                    .unwrap();
            }
            let (id, parent, kind) = KEPT[step];
            storage
                .create_session_with(id, "/work", parent, kind)
                .unwrap();
            storage
                .create_message(&Message::user_text(id, format!("wombat {id}")))
                .unwrap();
        }
        storage.archive_session("old-archived").unwrap();
        storage.archive_session("mine-archived").unwrap();
        assert!(hits(&storage, "quokka").contains("old"));

        let guard = storage.conn_lock_for_test().unwrap();
        guard
            .execute_batch(
                "DROP TABLE scheduled_timers;
                 DROP TABLE scheduled_runs;
                 CREATE TABLE IF NOT EXISTS automation_runs (
                     id TEXT PRIMARY KEY, automation_id TEXT NOT NULL,
                     trigger TEXT NOT NULL, started_at TEXT NOT NULL,
                     ended_at TEXT, outcome TEXT, backend TEXT NOT NULL,
                     output_ref TEXT);
                 CREATE INDEX IF NOT EXISTS idx_automation_runs_automation
                     ON automation_runs(automation_id, started_at DESC);
                 INSERT INTO automation_runs VALUES ('run', 'nightly', 'schedule',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z', 'success',
                     'local', 'old');
                 UPDATE settings SET value = '28' WHERE key = 'schema_version';",
            )
            .unwrap();
    }

    assert_upgraded(&Storage::open(&path).unwrap());
    // The second start finds nothing left to do.
    assert_upgraded(&Storage::open(&path).unwrap());
}

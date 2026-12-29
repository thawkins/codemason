//! The upgrade removes what the schedulers before the scheduled jobs left (the
//! run history of automations, the cron jobs, and the sessions of both) and
//! leaves every other session alone. Two processes may start it at the same
//! time.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use codemason_storage::storage::{SessionKind, SessionPresence, SessionSearchParams, Storage};
use codemason_types::message::Message;

/// The sessions the upgrade must keep, each with one message.
const KEPT: [(&str, Option<&str>, SessionKind); 6] = [
    ("mine", None, SessionKind::Interactive),
    ("mine-archived", None, SessionKind::Interactive),
    ("mine-child", Some("mine"), SessionKind::Subagent),
    ("mine-mate", Some("mine"), SessionKind::Teammate),
    ("mine-skill", Some("mine"), SessionKind::Skill),
    ("flow", None, SessionKind::Workflow),
];

/// The sessions of old runs: id, parent and stored kind.
const OLD: [(&str, Option<&str>, &str); 6] = [
    ("old", None, "automation"),
    ("old-child", Some("old"), "subagent"),
    ("old-grandchild", Some("old-child"), "subagent"),
    ("old-archived", None, "automation"),
    ("clock", None, "cron"),
    ("clock-child", Some("clock"), "subagent"),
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

/// Creates a session of a kind that may no longer exist, with one message.
fn old_session(storage: &Storage, id: &str, parent: Option<&str>, kind: &str) {
    storage
        .create_session_with(id, "/work", parent, SessionKind::Subagent)
        .unwrap();
    let guard = storage.conn_lock_for_test().unwrap();
    guard
        .execute("UPDATE sessions SET kind = ?1 WHERE id = ?2", (kind, id))
        .unwrap();
    drop(guard);
    storage
        .create_message(&Message::user_text(id, "quokka"))
        .unwrap();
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
    assert_eq!(indexed.unwrap(), 6, "entries in the search index");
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
                old_session(&storage, id, *parent, kind);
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

/// The sessions of cron jobs: id, parent and stored kind.
const CRON: [(&str, Option<&str>, &str); 3] = [
    ("job", None, "cron"),
    ("job-child", Some("job"), "subagent"),
    ("job-archived", None, "cron"),
];

/// Sessions beside them that stay; `mine` has the title of the job.
const BESIDE: [(&str, SessionKind); 3] = [
    ("mine", SessionKind::Interactive),
    ("config-run", SessionKind::ScheduledRun),
    ("flow", SessionKind::Workflow),
];

/// Asserts that the cron jobs and their sessions are gone, and only those.
fn assert_cron_removed(storage: &Storage) {
    let tables = "SELECT name FROM sqlite_master WHERE name LIKE '%cron%'";
    assert_eq!(column(storage, tables), BTreeSet::new());
    let jobs = column(storage, "SELECT id FROM scheduled_jobs");
    assert_eq!(jobs, BTreeSet::new());

    let beside: BTreeSet<String> = BESIDE.iter().map(|(id, _)| (*id).to_string()).collect();
    for sql in [
        "SELECT id FROM sessions",
        "SELECT session_id FROM messages",
        "SELECT session_id FROM message_fts_keys",
    ] {
        assert_eq!(column(storage, sql), beside, "{sql}");
    }
    assert_eq!(hits(storage, "quokka"), BTreeSet::new());
    assert_eq!(hits(storage, "wombat"), beside);

    let ids: Vec<String> = CRON.iter().map(|(id, ..)| (*id).to_string()).collect();
    let presence = storage.session_presence(&ids).unwrap();
    for id in &ids {
        assert_eq!(presence.get(id), Some(&SessionPresence::Deleted), "{id}");
    }
    for (id, kind) in BESIDE {
        assert_eq!(storage.session_kind(id).unwrap(), Some(kind), "{id}");
        let messages = storage.get_messages(id).unwrap();
        assert_eq!(messages.len(), 1, "{id}");
        assert_eq!(messages[0].text_content(), format!("wombat {id}"));
    }
}

#[test]
fn the_upgrade_removes_cron_jobs_and_their_sessions() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).unwrap();
        for (id, parent, kind) in CRON {
            old_session(&storage, id, parent, kind);
        }
        for (id, kind) in BESIDE {
            storage
                .create_session_with(id, "/work", None, kind)
                .unwrap();
            storage
                .create_message(&Message::user_text(id, format!("wombat {id}")))
                .unwrap();
        }
        storage.update_session("job", "nightly").unwrap();
        storage.update_session("mine", "nightly").unwrap();
        storage.archive_session("job-archived").unwrap();
        assert!(hits(&storage, "quokka").contains("job"));

        let guard = storage.conn_lock_for_test().unwrap();
        guard
            .execute_batch(
                "DROP TABLE scheduled_jobs;
                 CREATE TABLE IF NOT EXISTS cron_events (
                     id TEXT PRIMARY KEY, agent_type TEXT NOT NULL,
                     prompt TEXT NOT NULL, schedule_form TEXT NOT NULL,
                     start_at TEXT, duration_secs INTEGER,
                     schedule_raw TEXT NOT NULL DEFAULT '',
                     enabled INTEGER NOT NULL DEFAULT 1, next_due TEXT NOT NULL,
                     created_at TEXT NOT NULL, last_fired TEXT);
                 CREATE INDEX IF NOT EXISTS idx_cron_events_next_due
                     ON cron_events(enabled, next_due);
                 INSERT INTO cron_events
                     (id, agent_type, prompt, schedule_form, next_due, created_at)
                     VALUES ('nightly', 'general', 'p', 'repeat_now',
                             '2027-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00'),
                            ('weekly', 'general', 'p', 'repeat_now',
                             '2027-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
                 UPDATE settings SET value = '30' WHERE key = 'schema_version';",
            )
            .unwrap();
    }

    assert_cron_removed(&Storage::open(&path).unwrap());
    // The second start finds nothing left to do.
    assert_cron_removed(&Storage::open(&path).unwrap());
}

/// Makes the database at `path` one of version 28 again.
fn downgrade(path: &Path) {
    let storage = Storage::open(path).unwrap();
    let guard = storage.conn_lock_for_test().unwrap();
    guard
        .execute_batch(
            "DROP TABLE scheduled_timers;
             DROP TABLE scheduled_runs;
             CREATE TABLE automation_runs (id TEXT PRIMARY KEY);
             UPDATE settings SET value = '28' WHERE key = 'schema_version';",
        )
        .unwrap();
}

#[test]
fn two_processes_can_upgrade_at_once() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    // Which opener comes first, and by how much, differs from round to round.
    for round in 0..20 {
        downgrade(&path);
        let start = Barrier::new(2);
        let opened = std::thread::scope(|scope| {
            let open = || {
                start.wait();
                Storage::open(&path).map(drop).map_err(|e| format!("{e:#}"))
            };
            let openers = [scope.spawn(open), scope.spawn(open)];
            openers.map(|opener| opener.join().unwrap())
        });
        assert_eq!(opened, [Ok(()), Ok(())], "round {round}");
        let storage = Storage::open(&path).unwrap();
        let runs = column(&storage, "SELECT id FROM scheduled_runs");
        assert_eq!(runs, BTreeSet::new(), "round {round}");
    }
}

#[test]
fn an_upgrade_waits_for_the_writer_before_it() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    downgrade(&path);
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    std::thread::scope(|scope| {
        let upgrade = scope.spawn(|| Storage::open(&path).map(drop));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!upgrade.is_finished(), "the upgrade must wait");
        // What the other process would have left: the current version.
        let version = codemason_storage::storage::SCHEMA_VERSION;
        writer
            .execute(
                "UPDATE settings SET value = ?1 WHERE key = 'schema_version'",
                [version.to_string()],
            )
            .unwrap();
        writer.execute_batch("COMMIT").unwrap();
        upgrade.join().unwrap().unwrap();
    });

    // It read the version again and left the rest alone.
    let tables = "SELECT name FROM sqlite_master WHERE name = 'automation_runs'";
    let left: String = writer.query_row(tables, [], |row| row.get(0)).unwrap();
    assert_eq!(left, "automation_runs");
}

#[test]
fn opening_a_current_database_does_not_wait_for_a_writer() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    drop(Storage::open(&path).unwrap());
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    let since = Instant::now();
    Storage::open(&path).unwrap();
    // An opener that needs the lock gives up only after 30 s.
    assert!(since.elapsed() < Duration::from_secs(15));
}

#[test]
fn a_version_32_database_gets_the_columns_and_keeps_its_jobs() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    drop(Storage::open(&path).unwrap());
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "ALTER TABLE scheduled_jobs DROP COLUMN workflow;
         ALTER TABLE scheduled_jobs DROP COLUMN workflow_inputs;
         ALTER TABLE scheduled_runs DROP COLUMN workflow;
         ALTER TABLE scheduled_runs DROP COLUMN workflow_run_id;
         ALTER TABLE scheduled_runs DROP COLUMN announced;
         ALTER TABLE workflow_runs DROP COLUMN from_job;
         INSERT INTO scheduled_jobs (id, agent, prompt, directory, schedule, enabled,
             stateful, reset_session, next_due, created_at)
             VALUES ('tides', 'general', 'check the tides', '/work', 'every 1h', 1, 0, 1,
             '2027-01-15T08:00:00+00:00', '2027-01-15T06:00:00+00:00');
         INSERT INTO scheduled_runs (id, source, job_id, directory, trigger, started_at,
             backend, owner, heartbeat_ms)
             VALUES ('r', 'app', 'tides', '/work', 'manual', '2027-01-15T07:00:00+00:00',
             'local', 'o', 0);
         INSERT INTO workflow_runs (id, name, source, inputs_json, working_dir,
             run_session_id, status, heartbeat_ms, started_ms)
             VALUES ('w', 'n', 's', '{}', '/work', 'session', 'waiting', 0, 0);
         UPDATE settings SET value = '32' WHERE key = 'schema_version';",
    )
    .unwrap();
    drop(old);

    let storage = Storage::open(&path).unwrap();

    let job = storage.app_job("tides").unwrap().unwrap();
    assert_eq!(job.agent(), Some("general"));
    assert_eq!(job.next_due.to_rfc3339(), "2027-01-15T08:00:00+00:00");
    for (sql, value) in [
        ("SELECT id FROM scheduled_runs WHERE workflow IS NULL", "r"),
        (
            "SELECT id FROM scheduled_runs WHERE workflow_run_id IS NULL",
            "r",
        ),
        ("SELECT announced FROM scheduled_runs", "[]"),
        ("SELECT CAST(from_job AS TEXT) FROM workflow_runs", "0"),
        (
            "SELECT id FROM scheduled_jobs WHERE workflow_inputs IS NULL",
            "tides",
        ),
    ] {
        assert_eq!(
            column(&storage, sql),
            BTreeSet::from([value.to_string()]),
            "{sql}"
        );
    }
}

#[test]
fn a_version_32_database_finds_the_run_of_a_session_by_index() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    drop(Storage::open(&path).unwrap());
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "DROP INDEX idx_workflow_runs_session;
         UPDATE settings SET value = '32' WHERE key = 'schema_version';",
    )
    .unwrap();
    drop(old);

    let storage = Storage::open(&path).unwrap();

    let indexes = "SELECT name FROM sqlite_master WHERE type = 'index'";
    assert!(column(&storage, indexes).contains("idx_workflow_runs_session"));
}

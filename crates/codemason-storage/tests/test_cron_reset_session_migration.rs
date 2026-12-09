//! Regression test for `cron_events.reset_session` and [`SCHEMA_VERSION`].
//!
//! The column says whether a scheduled run restarts its session or continues it.
//! It was added to the probe list in `add_task_columns` while `SCHEMA_VERSION`
//! still said 19, so a database written by that release already reports 19 and
//! takes `Storage::migrate`'s fast path: the `ALTER TABLE` never runs, the
//! `cron_events` table keeps its old shape, and every query that names the column
//! fails on the user's machine - and nowhere in CI, where every test starts from
//! a fresh database. The failure is total rather than occasional: `get_cron_event`
//! is what the Cron dialog draws its rows from and what the scheduler reads before
//! every fire, so both were dead with `no such column: reset_session`.
//!
//! This test starts from the shape the 19 release left behind: a `cron_events`
//! table without `reset_session`, reporting schema version 19, holding one event
//! written by a binary that could not name the column. It then checks that
//! reopening repairs the table, that the event stored before the option existed
//! still restarts its session (the behaviour it was created with), and that a
//! choice made afterwards round-trips through both the single read and the list.
//!
//! The fixture lives under the git-ignored `target/temp/` tree, so a test run
//! leaves the repository untouched.

use std::path::{Path, PathBuf};

use chrono::Utc;
use codemason_storage::{SCHEMA_VERSION, Storage};
use codemason_types::{CronEvent, CronSchedule};

/// The `schema_version` the release that added the column without bumping it
/// wrote. Frozen: it names what that binary left on disk, so it stays 19 however
/// far [`SCHEMA_VERSION`] moves on.
const PRE_RESET_SESSION_VERSION: &str = "19";

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    // Per-process directory, as the other migration tests use: a fixed shared
    // path lets a concurrent run of this test delete the database and its WAL
    // files from under this one mid-test.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/cron_reset_session_migration")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

/// Rewinds the open database to the shape the 19 release left behind: no
/// `reset_session` column, and its `schema_version`.
fn rewind_to_pre_reset_session(storage: &Storage) {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(&format!(
            "ALTER TABLE cron_events DROP COLUMN reset_session;
             UPDATE settings SET value = '{PRE_RESET_SESSION_VERSION}' \
             WHERE key = 'schema_version';"
        ))
        .expect("rewind to a pre-reset_session schema");
}

/// Whether the open database's `cron_events` table has the column.
fn has_reset_session(storage: &Storage) -> bool {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('cron_events') \
             WHERE name = 'reset_session'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .expect("read pragma_table_info")
        > 0
}

#[test]
fn test_upgrading_adds_reset_session_and_keeps_stored_events_restarting() {
    let path = db_path("upgrade");

    {
        let storage = Storage::open(&path).expect("create fixture database");
        rewind_to_pre_reset_session(&storage);

        // An event row the pre-`reset_session` release wrote: the column does not
        // exist yet, so the insert cannot name it, and the migration has to give
        // the row the behaviour that release had - restart the session each run.
        {
            let guard = storage.conn_lock_for_test().expect("lock");
            guard
                .execute(
                    "INSERT INTO cron_events \
                     (id, agent_type, prompt, schedule_form, start_at, duration_secs, \
                     schedule_raw, enabled, next_due, created_at, last_fired, stateful) \
                     VALUES ('legacy', 'general', 'Rebuild the index', 'repeat_now', NULL, \
                     3600, 'every 1h', 1, '2027-01-01T01:00:00+00:00', \
                     '2026-12-01T00:00:00+00:00', NULL, 0)",
                    [],
                )
                .expect("insert a legacy event");
        }
        assert!(
            !has_reset_session(&storage),
            "the fixture must start without the column, or it proves nothing"
        );

        // Drop the handle: only a fresh `open` runs the migration.
    }

    let storage = Storage::open(&path).expect("reopen the fixture database");

    assert!(
        has_reset_session(&storage),
        "the upgrade adds the column a version-19 database never got"
    );
    assert_eq!(
        storage
            .get_setting("schema_version")
            .expect("read schema_version")
            .expect("recorded"),
        SCHEMA_VERSION.to_string(),
        "the repair records the version that carries it"
    );

    // The reads the dialog and the scheduler use name the column, so this is the
    // call that failed with `no such column: reset_session` before the bump.
    let legacy = storage
        .get_cron_event("legacy")
        .expect("read the stored event")
        .expect("the stored event is still there");
    assert!(
        legacy.reset_session,
        "an event stored before the option existed keeps restarting its session"
    );
    assert_eq!(
        legacy.prompt, "Rebuild the index",
        "the repair leaves the stored event alone"
    );

    // A choice made after the upgrade round-trips, through the single read and
    // through the list `/cron list` and the dialog draw.
    let mut continuing = CronEvent::new(
        "continuing".to_string(),
        "general".to_string(),
        "Keep going".to_string(),
        CronSchedule::repeat_now(3_600),
        "every 1h".to_string(),
        Utc::now() + chrono::Duration::hours(1),
    );
    continuing.reset_session = false;
    storage
        .insert_cron_event(&continuing)
        .expect("insert a continuing event");

    let read = storage
        .get_cron_event("continuing")
        .expect("read")
        .expect("row exists");
    assert!(!read.reset_session, "the choice persisted");
    let listed = storage.list_cron_events().expect("list");
    let listed_legacy = listed
        .iter()
        .find(|row| row.id == "legacy")
        .expect("the legacy event is listed");
    assert!(
        listed_legacy.reset_session,
        "the list carries the repaired column's default"
    );
    let listed_continuing = listed
        .iter()
        .find(|row| row.id == "continuing")
        .expect("the continuing event is listed");
    assert!(
        !listed_continuing.reset_session,
        "the list carries the choice"
    );
}

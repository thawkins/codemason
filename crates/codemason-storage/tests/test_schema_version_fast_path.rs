//! Tests for the `schema_version` fast-path in `Storage::migrate`.
//!
//! On a warm start (existing DB with a matching `schema_version` setting),
//! `migrate` skips the full 34-statement `CREATE ... IF NOT EXISTS` batch
//! and the 7 `pragma_table_info` column probes, reducing `Storage::open`
//! from ~41 SQL round-trips to a single `CREATE TABLE` + `SELECT`.
//!
//! These tests verify:
//! - A fresh DB gets the full migration and the `schema_version` setting written.
//! - A second `Storage::open` on the same file hits the fast path (no re-migration).
//! - The `has_format_version` cache is set on the fast path so `get_session` /
//!   `list_sessions` skip their `pragma_table_info` probe.
//! - All tables/indexes are present after a fast-path open (schema is intact).

use codemason_storage::{SCHEMA_VERSION, Storage};

/// Returns a fresh temp file path for a file-backed database.
fn temp_db_path(name: &str) -> std::path::PathBuf {
    let dir = crate::test_temp_root().join("codemason-schema-version-test");
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
    path
}

/// A fresh database should have `schema_version` written to the `settings` table.
#[test]
fn fresh_db_writes_schema_version() {
    let path = temp_db_path("fresh-version.db");
    let storage = Storage::open(&path).expect("open storage");

    let version = storage
        .get_setting("schema_version")
        .expect("get setting")
        .expect("schema_version should be set after migration");
    assert_eq!(
        version,
        SCHEMA_VERSION.to_string(),
        "schema_version should match SCHEMA_VERSION after fresh migration"
    );

    drop(storage);
    let _ = std::fs::remove_file(&path);
}

/// A second `Storage::open` on an existing DB should hit the fast path
/// and still have a fully functional schema (all tables present).
#[test]
fn second_open_uses_fast_path_and_schema_is_intact() {
    let path = temp_db_path("second-open.db");

    // First open - full migration, writes schema_version.
    {
        let storage = Storage::open(&path).expect("first open");
        storage
            .create_session("sess-1", "/tmp/test")
            .expect("create session");
        // Verify the setting was written.
        let v = storage
            .get_setting("schema_version")
            .expect("get setting")
            .expect("version set");
        assert_eq!(v, SCHEMA_VERSION.to_string());
    }

    // Second open - fast path.  All CRUD must still work.
    {
        let storage = Storage::open(&path).expect("second open (fast path)");

        // Can read the session created by the first open.
        let row = storage
            .get_session("sess-1")
            .expect("get session")
            .expect("session exists");
        assert_eq!(row.id, "sess-1");

        // Can create a new session.
        storage
            .create_session("sess-2", "/tmp/test2")
            .expect("create session on fast path");

        // Can create and list tasks (exercises the todos table + new columns).
        storage
            .create_task_simple("todo-1", "sess-2", "Test", "pending", "")
            .expect("create todo on fast path");
        let todos = storage
            .list_tasks("sess-2", None)
            .expect("list todos on fast path");
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].id, "todo-1");

        // Can write and read a setting.
        storage
            .set_setting("test-key", "test-value")
            .expect("set setting on fast path");
        assert_eq!(
            storage.get_setting("test-key").expect("get setting"),
            Some("test-value".to_string())
        );

        // schema_version is still present (not clobbered by fast path).
        let v = storage
            .get_setting("schema_version")
            .expect("get setting")
            .expect("version set");
        assert_eq!(v, SCHEMA_VERSION.to_string());
    }

    let _ = std::fs::remove_file(&path);
}

/// The fast path must set `has_format_version` so `get_session` / `list_sessions`
/// skip the `pragma_table_info` round-trip.  Verify by reading a session on a
/// fast-path-opened storage and checking `format_version` is populated.
#[test]
fn fast_path_sets_has_format_version_cache() {
    let path = temp_db_path("fast-path-cache.db");

    // First open - full migration.
    {
        let storage = Storage::open(&path).expect("first open");
        storage
            .create_session("sess-cache", "/tmp/cache")
            .expect("create session");
    }

    // Second open - fast path.  get_session should return format_version == 1
    // without erroring, proving the cache was set correctly.
    let storage = Storage::open(&path).expect("second open (fast path)");
    let row = storage
        .get_session("sess-cache")
        .expect("get session")
        .expect("session exists");
    assert_eq!(row.format_version, 1);

    // list_sessions also exercises the cache.
    let listed = storage.list_sessions().expect("list sessions");
    let found = listed
        .iter()
        .find(|s| s.id == "sess-cache")
        .expect("session in list");
    assert_eq!(found.format_version, 1);

    let _ = std::fs::remove_file(&path);
}

/// In-memory databases are always fresh (no persisted settings), so they
/// always run the full migration batch.  Verify the schema is functional.
#[test]
fn in_memory_always_full_migration() {
    let storage = Storage::open_in_memory().expect("in-memory storage");
    storage
        .create_session("sess-mem", "/tmp/mem")
        .expect("create session");

    let row = storage
        .get_session("sess-mem")
        .expect("get session")
        .expect("session exists");
    assert_eq!(row.id, "sess-mem");
    assert_eq!(row.format_version, 1);

    // schema_version is written even for in-memory DBs.
    let v = storage
        .get_setting("schema_version")
        .expect("get setting")
        .expect("version set");
    assert_eq!(v, SCHEMA_VERSION.to_string());
}

/// A database written by an older build gets every column the current build
/// queries, even the ones added without a `SCHEMA_VERSION` bump at the time.
///
/// The fast path in [`Storage::migrate`] skips the whole DDL batch and every
/// column probe when the stored version already matches, so a column added to
/// an existing table without a bump exists on a fresh database and is missing
/// on every upgraded one - CI starts from a fresh database and never sees it.
/// `session_requests.automerge` shipped that way in version 15, and the queries
/// that name it (`Storage::autofix_bindings`) failed on every database that
/// predated it. This rewinds a current database to that exact state - version
/// 15, no `automerge` - and asserts the reopen repairs it.
#[test]
fn test_schema_version_fast_path_repairs_a_column_its_version_lacks() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/schema_fast_path_repair");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let path = dir.join("codemason.db");

    {
        let storage = Storage::open(&path).expect("first open");
        // A binding that predates the column, so the read below has a row.
        storage
            .set_session_request(&codemason_storage::SessionRequest {
                session_id: "sess-old".to_string(),
                forge: "github".to_string(),
                host: "github.com".to_string(),
                repo: "owner/repo".to_string(),
                number: 7,
                title: "an old binding".to_string(),
                web_url: "https://github.com/owner/repo/pull/7".to_string(),
                head_branch: "feature".to_string(),
                state: "open".to_string(),
            })
            .expect("bind a request");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(
                "ALTER TABLE session_requests DROP COLUMN automerge;
                 UPDATE settings SET value = '15' WHERE key = 'schema_version';",
            )
            .expect("rewind to the v15 shape");
    }

    let storage = Storage::open(&path).expect("reopen");
    let version = storage
        .get_setting("schema_version")
        .expect("get setting")
        .expect("version set");
    assert_eq!(
        version,
        SCHEMA_VERSION.to_string(),
        "the reopen records the current version"
    );
    let bindings = storage.autofix_bindings().expect("autofix_bindings works");
    assert_eq!(bindings.len(), 1, "the old binding survives the reopen");
    assert_eq!(bindings[0].request.number, 7);
    assert!(
        !bindings[0].state.automerge,
        "an upgraded binding starts with Auto-merge off"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A version-21 database gains the Auto-fix columns added without a bump.
///
/// `session_requests.forge_status` and `session_requests.autofix_wakeups`
/// joined the column probe in `migrate` while version 21 was already being
/// written, so a database from that release claims 21 and takes the fast path:
/// it keeps a `session_requests` table without either column, and every read of
/// it fails on `no such column: forge_status`. `autofix_bindings` is the first
/// such read, and `bind_session_request_watched` writes the same column, so
/// Auto-fix could neither list its bindings nor keep a new one. The version-22
/// bump is what repairs it; this rewinds a current database to that exact state
/// (version 21, neither column) and asserts the reopen repairs both.
#[test]
fn test_version_21_database_gains_the_autofix_columns_it_lacks() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/schema_version_21_autofix_columns");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let path = dir.join("codemason.db");

    {
        let storage = Storage::open(&path).expect("first open");
        storage
            .bind_session_request_watched(&codemason_storage::SessionRequest {
                session_id: "sess-v21".to_string(),
                forge: "github".to_string(),
                host: "github.com".to_string(),
                repo: "owner/repo".to_string(),
                number: 9,
                title: "a version 21 binding".to_string(),
                web_url: "https://github.com/owner/repo/pull/9".to_string(),
                head_branch: "feature".to_string(),
                state: "open".to_string(),
            })
            .expect("bind a watched request");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(
                "ALTER TABLE session_requests DROP COLUMN forge_status;
                 ALTER TABLE session_requests DROP COLUMN autofix_wakeups;
                 UPDATE settings SET value = '21' WHERE key = 'schema_version';",
            )
            .expect("rewind to the v21 shape");
    }

    let storage = Storage::open(&path).expect("reopen");
    let bindings = storage
        .autofix_bindings()
        .expect("autofix_bindings works on a repaired version-21 database");
    assert_eq!(bindings.len(), 1, "the version-21 binding survives");
    assert_eq!(bindings[0].request.number, 9);
    assert!(
        bindings[0].state.enabled,
        "a watched binding keeps Auto-fix on"
    );
    assert_eq!(
        bindings[0].state.forge_status, None,
        "no poll had recorded a forge status before the repair"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A version-30 database gains what the session map stores, and one that
/// already has it opens unchanged.
#[test]
fn test_a_version_30_database_gains_the_map_columns() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/schema_version_30_map_columns");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let path = dir.join("codemason.db");

    {
        let storage = Storage::open(&path).expect("first open");
        storage
            .create_session("src", "/nonexistent/p")
            .expect("session");
        storage
            .conn_lock_for_test()
            .expect("lock")
            .execute_batch(
                "ALTER TABLE sessions DROP COLUMN forked_from;
                 ALTER TABLE session_request_history DROP COLUMN base_branch;
                 DROP TABLE session_run_ends;
                 UPDATE settings SET value = '30' WHERE key = 'schema_version';",
            )
            .expect("rewind to the v30 shape");
    }

    {
        let storage = Storage::open(&path).expect("reopen");
        storage.fork_session("src", "copy", "copy").expect("fork");
        assert!(storage.request_bases().expect("bases").is_empty());
        assert_eq!(storage.run_ends().expect("ends"), []);
        storage
            .conn_lock_for_test()
            .expect("lock")
            .execute(
                "UPDATE settings SET value = '30' WHERE key = 'schema_version'",
                [],
            )
            .expect("claim v30 while the columns exist");
    }

    let storage = Storage::open(&path).expect("migrate again");
    assert_eq!(storage.session_forks().expect("forks")["copy"], "src");

    let _ = std::fs::remove_dir_all(&dir);
}

/// A version-31 database, which has the jobs created in the app but nothing of
/// the session map, gains what the map stores and keeps its jobs and their
/// sessions. A version-30 one, which has neither, gains both. A version-31 one of
/// the branch that brought the map has its data, and the old scheduler in place of
/// the jobs of the app.
#[test]
fn test_a_version_31_database_gains_the_map_columns_and_keeps_its_jobs() {
    use codemason_storage::{AppJob, SessionKind};

    let job = |id: &str| {
        AppJob::new(
            id.into(),
            "general".into(),
            "check the tides".into(),
            "/nonexistent/p".into(),
            "every 1h",
            chrono::DateTime::from_timestamp(1_800_000_000, 0).expect("time"),
        )
        .expect("job")
    };
    for (version, has_jobs, has_map) in [
        ("30", false, false),
        ("31", false, true),
        ("31", true, false),
    ] {
        let case = format!("{version}, jobs: {has_jobs}, map: {has_map}");
        let dir = crate::test_temp_dir().expect("temp dir");
        let path = dir.path().join("codemason.db");
        {
            let storage = Storage::open(&path).expect("first open");
            storage
                .create_session("src", "/nonexistent/p")
                .expect("session");
            storage
                .create_session_with("tides", "/nonexistent/p", None, SessionKind::Scheduled)
                .expect("session of the job");
            assert!(storage.insert_app_job(&job("tides")).expect("insert"));
            let guard = storage.conn_lock_for_test().expect("lock");
            guard
                .execute_batch(&format!(
                    "UPDATE settings SET value = '{version}' WHERE key = 'schema_version';"
                ))
                .expect("rewind the version");
            if has_map {
                guard
                    .execute_batch(
                        "UPDATE sessions SET forked_from = 'gone' WHERE id = 'tides';
                         INSERT INTO session_run_ends (session_id, kind, data, ended_at)
                             VALUES ('tides', 'loop', '{}', 1);",
                    )
                    .expect("data of the map");
            } else {
                guard
                    .execute_batch(
                        "ALTER TABLE sessions DROP COLUMN forked_from;
                         ALTER TABLE session_request_history DROP COLUMN base_branch;
                         DROP TABLE session_run_ends;",
                    )
                    .expect("no map yet");
            }
            if !has_jobs {
                guard
                    .execute_batch(
                        "DROP TABLE scheduled_jobs;
                         CREATE TABLE cron_events (id TEXT PRIMARY KEY);", // old-name-ok: a table of an old database
                    )
                    .expect("no jobs of the app yet");
            }
        }

        let storage = Storage::open(&path).expect("reopen");
        assert_eq!(
            storage.get_setting("schema_version").expect("setting"),
            Some(SCHEMA_VERSION.to_string()),
            "{case}"
        );
        storage.fork_session("src", "copy", "copy").expect("fork");
        assert_eq!(storage.session_forks().expect("forks")["copy"], "src");
        assert!(storage.request_bases().expect("bases").is_empty());
        let ends = storage.run_ends().expect("ends").len();
        assert_eq!(ends, usize::from(has_map), "{case}");
        let forks = storage.session_forks().expect("forks");
        assert_eq!(forks.contains_key("tides"), has_map, "{case}");
        storage.delete_session("src").expect("delete");
        let kept = storage.app_job("tides").expect("jobs");
        assert_eq!(kept.is_some(), has_jobs, "{case}");
        let sessions = storage.scheduled_session_ids().expect("ids");
        assert!(sessions.contains("tides"), "{case}: its session stays");
        assert!(storage.insert_app_job(&job("new")).expect("insert"));
        let guard = storage.conn_lock_for_test().expect("lock");
        let left: i64 = guard
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'cron_events'", // old-name-ok: proves that it is gone
                [],
                |row| row.get(0),
            )
            .expect("tables");
        assert_eq!(left, 0, "{case}: the old scheduler is gone");
    }
}

/// A version-32 database has no `autofix_default_off`, which every bind names:
/// it gains the column, keeps its binding, and reads an off as the user's own.
#[test]
fn test_a_version_32_database_gains_the_autofix_default_off_column() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("codemason.db");
    let request = |number: u64| codemason_storage::SessionRequest {
        session_id: "s".to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number,
        title: "Fix".to_string(),
        web_url: format!("https://github.com/o/r/pull/{number}"),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    };
    {
        let storage = Storage::open(&path).expect("first open");
        storage
            .create_session("s", "/nonexistent/p")
            .expect("session");
        storage
            .bind_session_request(&request(1), false)
            .expect("bind");
        storage
            .conn_lock_for_test()
            .expect("lock")
            .execute_batch(
                "ALTER TABLE session_requests DROP COLUMN autofix_default_off;
                 UPDATE settings SET value = '32' WHERE key = 'schema_version';",
            )
            .expect("rewind to the v32 shape");
    }

    let storage = Storage::open(&path).expect("migrate");
    assert_eq!(
        storage.session_request("s").expect("read"),
        Some(request(1)),
        "the binding is kept"
    );
    storage
        .bind_session_request(&request(2), true)
        .expect("a bind works on the migrated database");
    let state = storage.session_autofix("s").expect("read").expect("bound");
    assert!(!state.enabled, "an off from before is kept");
}

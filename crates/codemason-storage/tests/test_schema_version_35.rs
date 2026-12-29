//! Versions 33 and 34 were given twice: `main` used them for Auto-fix and the
//! loops, and the branch for jobs that run a workflow used 33 for its columns.
//! Version 35 brings each of these databases to the same shape.

use std::collections::BTreeSet;
use std::path::Path;

use codemason_storage::storage::{SCHEMA_VERSION, SessionRequest, Storage};

/// Takes away what version 33 of `main` added.
const WITHOUT_AUTOFIX_DEFAULT: &str =
    "ALTER TABLE session_requests DROP COLUMN autofix_default_off;";
/// Takes away what version 34 of `main` added.
const WITHOUT_LOOPS: &str = "DROP TABLE session_loops;";
/// Takes away what the jobs that run a workflow added.
const WITHOUT_WORKFLOW_JOBS: &str = "DROP INDEX idx_workflow_runs_session;
    ALTER TABLE scheduled_jobs DROP COLUMN workflow;
    ALTER TABLE scheduled_jobs DROP COLUMN workflow_inputs;
    ALTER TABLE scheduled_runs DROP COLUMN workflow;
    ALTER TABLE scheduled_runs DROP COLUMN workflow_run_id;
    ALTER TABLE scheduled_runs DROP COLUMN announced;
    ALTER TABLE workflow_runs DROP COLUMN from_job;";

/// What the two sides added, as [`shape`] writes it.
const ADDED: [&str; 9] = [
    "session_requests.autofix_default_off",
    "session_loops.session_id",
    "scheduled_jobs.workflow",
    "scheduled_jobs.workflow_inputs",
    "scheduled_runs.workflow",
    "scheduled_runs.workflow_run_id",
    "scheduled_runs.announced",
    "workflow_runs.from_job",
    "index idx_workflow_runs_session",
];

/// Rows in the columns that every one of the old versions has.
const ROWS: &str = "INSERT INTO scheduled_jobs (id, agent, prompt, directory, schedule, enabled,
        stateful, reset_session, next_due, created_at)
        VALUES ('tides', 'general', 'check the tides', '/work', 'every 1h', 1, 0, 1,
        '2027-01-15T08:00:00+00:00', '2027-01-15T06:00:00+00:00');
    INSERT INTO scheduled_runs (id, source, job_id, directory, trigger, started_at,
        backend, owner, heartbeat_ms)
        VALUES ('r', 'app', 'tides', '/work', 'manual', '2027-01-15T07:00:00+00:00',
        'local', 'o', 0);
    INSERT INTO workflow_runs (id, name, source, inputs_json, working_dir,
        run_session_id, status, heartbeat_ms, started_ms)
        VALUES ('w', 'n', 's', '{}', '/work', 'session', 'waiting', 0, 0);";

/// Reads one text from each row that must be kept.
const KEPT: [(&str, &str); 5] = [
    ("SELECT id FROM sessions", "s"),
    ("SELECT repo FROM session_requests", "o/r"),
    ("SELECT prompt FROM scheduled_jobs", "check the tides"),
    ("SELECT job_id FROM scheduled_runs", "tides"),
    ("SELECT status FROM workflow_runs", "waiting"),
];

/// The first column of every row of `sql`.
fn column(db: &rusqlite::Connection, sql: &str) -> BTreeSet<String> {
    let mut statement = db.prepare(sql).unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// Every column of every table, and every index.
fn shape(db: &rusqlite::Connection) -> BTreeSet<String> {
    column(
        db,
        "SELECT m.name || '.' || c.name FROM sqlite_master m, pragma_table_info(m.name) c
             WHERE m.type = 'table'
         UNION SELECT 'index ' || name FROM sqlite_master WHERE type = 'index'",
    )
}

/// What a second opening must leave alone: when the version was written, and how
/// often the tables were changed.
fn stamps(db: &rusqlite::Connection) -> BTreeSet<String> {
    column(
        db,
        "SELECT key || value || updated_at FROM settings
         UNION SELECT CAST(schema_version AS TEXT) FROM pragma_schema_version",
    )
}

/// Opens a database that is of version `version` after `rewind`, with one row for
/// each table concerned and the rows of `extra`, and checks that it becomes
/// complete, keeps its rows and is left alone afterwards.
fn assert_brought_up_to_date(version: u32, rewind: &[&str], extra: &str, kept: &[(&str, &str)]) {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage.create_session("s", "/nonexistent/p").unwrap();
    let request = SessionRequest {
        session_id: "s".to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number: 1,
        title: "Fix".to_string(),
        web_url: "https://github.com/o/r/pull/1".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    };
    storage.bind_session_request(&request, false).unwrap();
    drop(storage);
    let old = rusqlite::Connection::open(&path).unwrap();
    let complete = shape(&old);
    for statements in rewind {
        old.execute_batch(statements).unwrap();
    }
    old.execute_batch(ROWS).unwrap();
    old.execute_batch(extra).unwrap();
    old.execute(
        "UPDATE settings SET value = ?1 WHERE key = 'schema_version'",
        [version.to_string()],
    )
    .unwrap();
    assert_ne!(shape(&old), complete, "the old shape lacks something");
    drop(old);

    let first = open_and_read(&path, kept);
    for added in ADDED {
        assert!(first.0.contains(added), "{added} is missing");
    }
    assert_eq!(first.0, complete);

    assert_eq!(
        open_and_read(&path, kept),
        first,
        "a second opening changes nothing"
    );
}

/// Opens the database at `path` as the app does, checks its rows and its version,
/// and returns its shape and stamps.
fn open_and_read(path: &Path, kept: &[(&str, &str)]) -> (BTreeSet<String>, BTreeSet<String>) {
    drop(Storage::open(path).unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    for (sql, value) in KEPT.iter().chain(kept) {
        assert_eq!(
            column(&db, sql),
            BTreeSet::from([(*value).to_string()]),
            "{sql}"
        );
    }
    let stored = column(
        &db,
        "SELECT value FROM settings WHERE key = 'schema_version'",
    );
    assert_eq!(stored, BTreeSet::from([SCHEMA_VERSION.to_string()]));
    (shape(&db), stamps(&db))
}

#[test]
fn a_version_32_database_gets_what_both_sides_added() {
    let rewind = [
        WITHOUT_AUTOFIX_DEFAULT,
        WITHOUT_LOOPS,
        WITHOUT_WORKFLOW_JOBS,
    ];
    assert_brought_up_to_date(32, &rewind, "", &[]);
}

#[test]
fn a_version_33_database_of_main_gets_the_loops_and_the_workflow_jobs() {
    let off = "UPDATE session_requests SET autofix_default_off = 1;";
    let kept = [(
        "SELECT CAST(autofix_default_off AS TEXT) FROM session_requests",
        "1",
    )];
    assert_brought_up_to_date(33, &[WITHOUT_LOOPS, WITHOUT_WORKFLOW_JOBS], off, &kept);
}

#[test]
fn a_version_34_database_of_main_gets_the_workflow_jobs() {
    let a_loop = "INSERT INTO session_loops (session_id, spec, state, steps, tokens,
        goal_checks, heartbeat_ms, started_at, changed_at)
        VALUES ('s', '{}', 'paused', 3, 40, 0, 0, 0, 0);";
    let kept = [("SELECT state FROM session_loops", "paused")];
    assert_brought_up_to_date(34, &[WITHOUT_WORKFLOW_JOBS], a_loop, &kept);
}

/// Its number is that of a database of `main`, which has other columns.
#[test]
fn a_version_33_database_of_the_workflow_jobs_gets_what_main_added() {
    let linked = "UPDATE scheduled_jobs SET workflow = 'release', workflow_inputs = '{}';
        UPDATE scheduled_runs SET workflow = 'release', workflow_run_id = 'w',
            announced = '[\"accept\"]';
        UPDATE workflow_runs SET from_job = 1;";
    let kept = [
        ("SELECT workflow FROM scheduled_jobs", "release"),
        ("SELECT workflow_inputs FROM scheduled_jobs", "{}"),
        ("SELECT workflow_run_id FROM scheduled_runs", "w"),
        ("SELECT announced FROM scheduled_runs", "[\"accept\"]"),
        ("SELECT CAST(from_job AS TEXT) FROM workflow_runs", "1"),
    ];
    assert_brought_up_to_date(33, &[WITHOUT_AUTOFIX_DEFAULT, WITHOUT_LOOPS], linked, &kept);
}

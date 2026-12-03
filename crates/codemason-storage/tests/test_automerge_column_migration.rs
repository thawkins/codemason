//! Regression test for the `session_requests.automerge` column and
//! `SCHEMA_VERSION`.
//!
//! "Auto-merge" added `automerge` to the `add_session_columns` batch without
//! bumping [`SCHEMA_VERSION`]. A database written by the previous release
//! therefore reported itself current and took the fast path, so the `ALTER
//! TABLE` never ran and the column was never created. Every read that names
//! the column then failed (`session_autofix`, `automerge_armed`,
//! `autofix_bindings`), while `autofix_watch_list` kept working because it
//! does not select it - which is why the GUI counted a watched request in the
//! Auto-fix tab title yet drew an empty panel.
//!
//! A fixture lives under the git-ignored `target/temp/` tree, so a test run
//! leaves the repository untouched.

use std::path::{Path, PathBuf};

use codemason_storage::{SCHEMA_VERSION, SessionRequest, Storage};

/// The `schema_version` the release before Auto-merge wrote. Frozen: it names
/// what that binary left on disk, so it stays 15 however far
/// [`SCHEMA_VERSION`] moves on.
const PRE_AUTOMERGE_VERSION: &str = "15";

/// A fresh database file unique to `name`, under the git-ignored
/// `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    // Per-process directory: a fixed shared path let a concurrent run of this
    // test (another checkout, or a second nextest run) delete the database and
    // its WAL files from under this one mid-test, so the reopen would see a
    // half-written schema rather than the rewound one.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/automerge_column")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

fn request() -> SessionRequest {
    SessionRequest {
        session_id: "s".to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number: 7,
        title: "Fix".to_string(),
        web_url: "https://github.com/o/r/pull/7".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    }
}

/// Rewinds the open database to the shape the pre-Auto-merge release left
/// behind: no `automerge` column, and its `schema_version`.
fn rewind_to_pre_automerge(storage: &Storage) {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(&format!(
            "ALTER TABLE session_requests DROP COLUMN automerge;
             UPDATE settings SET value = '{PRE_AUTOMERGE_VERSION}' WHERE key = 'schema_version';"
        ))
        .expect("rewind to a pre-automerge schema");
}

/// Reopening a database that reports the pre-Auto-merge version must re-run
/// the migration and re-create `automerge`, so the reads that name it work.
#[test]
fn test_automerge_column_is_restored_when_reopening_a_stale_version() {
    let path = db_path("reopen");

    // A current database with one watched request bound.
    {
        let storage = Storage::open(&path).expect("open");
        storage
            .create_session("s", "/work/project")
            .expect("create session");
        storage
            .set_session_request(&request())
            .expect("bind request");
        assert!(
            storage
                .set_session_automerge("s", true)
                .expect("automerge on"),
            "the binding exists, so Auto-merge is turned on"
        );
        assert!(
            storage
                .session_autofix("s")
                .expect("session_autofix")
                .expect("bound")
                .automerge,
            "the fixture starts with Auto-merge on"
        );
    }

    rewind_to_pre_automerge(&Storage::open(&path).expect("reopen to rewind"));

    // Reopening must take the migration path, not the fast path on a version
    // that is no longer current.
    let storage = Storage::open(&path).expect("migrate");

    {
        let guard = storage.conn_lock_for_test().expect("lock");
        let present: i64 = guard
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('session_requests') WHERE name = 'automerge'",
                [],
                |r| r.get(0),
            )
            .expect("probe automerge");
        assert_eq!(present, 1, "the migration must re-create `automerge`");
        let version: String = guard
            .query_row(
                "SELECT value FROM settings WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .expect("read schema_version");
        assert_eq!(
            version,
            SCHEMA_VERSION.to_string(),
            "the migration must record the current SCHEMA_VERSION"
        );
    }

    // The three reads that name the column are the ones that broke: each must
    // now succeed rather than return a `no such column` error.
    let state = storage
        .session_autofix("s")
        .expect("session_autofix must not fail on a migrated database")
        .expect("the binding survives the rewind");
    assert!(state.enabled, "Auto-fix is still on for the binding");
    assert!(
        !state.automerge,
        "the re-created column takes its DEFAULT 0, so Auto-merge reads off"
    );

    let bindings = storage
        .autofix_bindings()
        .expect("autofix_bindings must not fail on a migrated database");
    assert_eq!(bindings.len(), 1, "the binding is reported");
    assert_eq!(bindings[0].request.session_id, "s");
    assert!(!bindings[0].state.automerge);

    assert!(
        !storage
            .automerge_armed(&request())
            .expect("automerge_armed must not fail on a migrated database"),
        "Auto-merge is off, so the watcher is not armed to merge"
    );

    // The write path works on the migrated schema too.
    assert!(
        storage
            .set_session_automerge("s", true)
            .expect("automerge on"),
        "turning Auto-merge on must succeed on the migrated database"
    );
    assert!(
        storage
            .automerge_armed(&request())
            .expect("automerge_armed after turning it on"),
        "Auto-merge on for a live binding arms the watcher"
    );
}

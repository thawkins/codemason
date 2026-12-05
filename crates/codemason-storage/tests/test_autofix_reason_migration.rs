//! Regression test for the `autofix_events.reason` column and
//! `SCHEMA_VERSION`.
//!
//! The Auto-fix panel lists a request's wake-ups with the reason each one fired,
//! which added `reason` to `autofix_events` and bumped [`SCHEMA_VERSION`] to 17.
//! A database written by the previous release has no such column, so the `ALTER
//! TABLE` in the migration path is what puts it there. The tests over a fresh
//! database cannot see that: `CREATE TABLE IF NOT EXISTS` already carries
//! `reason`, so they pass whatever the migration does.
//!
//! This one starts from the shape the pre-reason release left behind - an
//! `autofix_events` table without `reason`, reporting schema version 16 - and
//! checks both halves of the upgrade: the wake-up the old release recorded is
//! still listed and still dedups its item, with an empty reason, and a wake-up
//! recorded afterwards keeps its summary.
//!
//! The fixture lives under the git-ignored `target/temp/` tree, so a test run
//! leaves the repository untouched.

use std::path::{Path, PathBuf};

use codemason_storage::{DedupScope, SCHEMA_VERSION, SessionRequest, Storage};

/// The `schema_version` the release before the wake-up reason wrote. Frozen: it
/// names what that binary left on disk, so it stays 16 however far
/// [`SCHEMA_VERSION`] moves on.
const PRE_REASON_VERSION: &str = "16";

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    // Per-process directory, as `test_automerge_column_migration` uses: a fixed
    // shared path lets a concurrent run of this test delete the database and its
    // WAL files from under this one mid-test.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/autofix_reason")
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

fn note(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// Rewinds the open database to the shape the pre-reason release left behind:
/// no `reason` column, and its `schema_version`.
fn rewind_to_pre_reason(storage: &Storage) {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(&format!(
            "ALTER TABLE autofix_events DROP COLUMN reason;
             UPDATE settings SET value = '{PRE_REASON_VERSION}' WHERE key = 'schema_version';"
        ))
        .expect("rewind to a pre-reason schema");
}

/// Reopening a database that reports schema version 16 must add `reason`, keep
/// the wake-ups the old release recorded (with an empty reason, and their dedup
/// state intact) and store the summary of the next wake-up.
#[test]
fn test_wakeup_reasons_survive_upgrading_a_database_that_had_none() {
    let path = db_path("reopen");

    // A current database with one watched request, bound and already woken
    // about one review comment.
    {
        let storage = Storage::open(&path).expect("open");
        storage
            .create_session("s", "/work/project")
            .expect("create session");
        storage
            .set_session_request(&request())
            .expect("bind request");
        assert!(storage.set_session_autofix("s", true).expect("autofix on"));
        assert_eq!(
            storage
                .record_autofix_wakeup(
                    &request(),
                    SHA_A,
                    "review",
                    &note("note:501"),
                    "PR #7 auto-fix: new review comments (attempt 1/3)",
                    DedupScope::Ever,
                )
                .expect("record the wake-up"),
            note("note:501")
        );
    }

    rewind_to_pre_reason(&Storage::open(&path).expect("reopen to rewind"));

    // Reopening must take the migration path; the fast path only runs for a
    // database that already reports the current `SCHEMA_VERSION`.
    let storage = Storage::open(&path).expect("migrate");

    {
        let guard = storage.conn_lock_for_test().expect("lock");
        let present: i64 = guard
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('autofix_events') WHERE name = 'reason'",
                [],
                |r| r.get(0),
            )
            .expect("probe reason");
        assert_eq!(present, 1, "the migration must re-create `reason`");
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

    // The wake-up the previous release recorded is still listed, and the column
    // it did not have reads as no reason rather than as garbage or a lost row.
    let legacy = storage
        .autofix_wakeups(&request(), 10)
        .expect("read the legacy wake-up");
    assert_eq!(legacy.len(), 1, "the recorded wake-up survives the upgrade");
    assert_eq!(legacy[0].kind, "review");
    assert_eq!(legacy[0].head_sha, SHA_A);
    assert_eq!(
        legacy[0].reason, "",
        "a row from before the column has no reason, which the panel renders as its kind"
    );

    // The upgrade must not disturb the primary key dedup reads: the item the old
    // release acted on is still known, so the read and the write path both
    // refuse it - a second wake-up must not be recorded for it.
    assert!(
        storage
            .new_autofix_items("s", SHA_B, "review", &note("note:501"), DedupScope::Ever)
            .expect("read the fresh items")
            .is_empty(),
        "the legacy wake-up still dedups its item"
    );
    assert!(
        storage
            .record_autofix_wakeup(
                &request(),
                SHA_B,
                "review",
                &note("note:501"),
                "PR #7 auto-fix: new review comments (attempt 2/3)",
                DedupScope::Ever,
            )
            .expect("record again")
            .is_empty(),
        "the write path agrees with the read after the upgrade"
    );

    // A wake-up recorded on the migrated schema keeps the summary that tells the
    // panel why it fired.
    assert_eq!(
        storage
            .record_autofix_wakeup(
                &request(),
                SHA_B,
                "ci",
                &note("check:1"),
                "PR #7 auto-fix: CI failed (attempt 1/3)",
                DedupScope::HeadCommit,
            )
            .expect("record the CI wake-up"),
        note("check:1")
    );
    let wakeups = storage
        .autofix_wakeups(&request(), 10)
        .expect("read the wake-ups");
    assert_eq!(wakeups.len(), 2, "both wake-ups are listed: {wakeups:?}");
    let ci = wakeups
        .iter()
        .find(|wakeup| wakeup.kind == "ci")
        .expect("the new wake-up is listed");
    assert_eq!(
        ci.reason, "PR #7 auto-fix: CI failed (attempt 1/3)",
        "the summary survives a round trip through the migrated table"
    );
    let legacy_again = wakeups
        .iter()
        .find(|wakeup| wakeup.kind == "review")
        .expect("the legacy wake-up is still listed");
    assert_eq!(
        legacy_again.reason, "",
        "and the upgraded row still carries no reason"
    );
}

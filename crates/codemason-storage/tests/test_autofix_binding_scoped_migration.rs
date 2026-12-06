//! Regression test for the `autofix_events.binding_scoped` column and
//! [`SCHEMA_VERSION`].
//!
//! The column tells the age prune which dedup identities live for the whole
//! binding, and it was added by an `ALTER TABLE` in the migration path *after*
//! `SCHEMA_VERSION` had already been bumped to 17 for `autofix_events.reason`.
//! A database written by that 17 release already reports 17, so it takes
//! `Storage::migrate`'s fast path and the `ALTER TABLE` never runs. Every write
//! that names the column then fails on the user's machine - and nowhere in CI,
//! where every test starts from a fresh database whose `CREATE TABLE` carries
//! it. Auto-fix showed exactly that: the watcher polled, found an open review
//! comment on every tick, failed to record the wake-up and went silent.
//!
//! This test starts from the shape the 17 release left behind: an
//! `autofix_events` table without `binding_scoped`, reporting schema version 17.
//! It then checks that reopening repairs it - the column is back, and both a
//! binding-scoped wake-up (`DedupScope::Ever`, the review kind) and a
//! per-commit one (`DedupScope::HeadCommit`, the CI kind) are recorded and
//! dedup their items.
//!
//! The column is also how the age prune tells the two identities apart, and a
//! row the old release wrote cannot carry it, so the migration has to infer each
//! row's scope from its kind. The fixture therefore also holds an aged review
//! item and an aged CI item at a commit the branch has moved past, and the prune
//! at the end must keep the first (its identity lives for the binding) while
//! dropping the second (it only ever covered that commit). Without the inferred
//! scope the review row is deleted too, and the next poll reads the comment the
//! session already answered as new.
//!
//! The fixture lives under the git-ignored `target/temp/` tree, so a test run
//! leaves the repository untouched.

use std::path::{Path, PathBuf};

use codemason_storage::{DedupScope, SCHEMA_VERSION, SessionRequest, Storage};

/// The `schema_version` the release that added the column without bumping it
/// wrote. Frozen: it names what that binary left on disk, so it stays 17
/// however far [`SCHEMA_VERSION`] moves on.
const PRE_BINDING_SCOPED_VERSION: &str = "17";

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// The commit the pre-`binding_scoped` release recorded its rows at: the branch
/// has long moved past it by the time the upgrade happens.
const SHA_OLD: &str = "cccccccccccccccccccccccccccccccccccccccc";
/// How old those rows are, in days - past the 30-day window the prune below
/// uses, so only the row's scope can keep it.
const AGED_DAYS: i64 = 60;

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    // Per-process directory, as the other migration tests use: a fixed shared
    // path lets a concurrent run of this test delete the database and its WAL
    // files from under this one mid-test.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/autofix_binding_scoped")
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
        number: 198,
        title: "Fix".to_string(),
        web_url: "https://github.com/o/r/pull/198".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    }
}

fn note(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// Rewinds the open database to the shape the pre-`binding_scoped` release left
/// behind: no such column, and its `schema_version`.
fn rewind_to_pre_binding_scoped(storage: &Storage) {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(&format!(
            "ALTER TABLE autofix_events DROP COLUMN binding_scoped;
             UPDATE settings SET value = '{PRE_BINDING_SCOPED_VERSION}' \
             WHERE key = 'schema_version';"
        ))
        .expect("rewind to a pre-binding_scoped schema");
}

/// Records an event row the way the pre-`binding_scoped` release did: the column
/// does not exist yet, so the row cannot say whether its identity lives for the
/// binding, and the migration has to infer that from `kind`.
fn insert_legacy_event(storage: &Storage, kind: &str, item: &str, days_ago: i64) {
    let fired_at = (chrono::Utc::now() - chrono::Duration::days(days_ago)).to_rfc3339();
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute(
            "INSERT INTO autofix_events \
                 (session_id, head_sha, kind, item_id, fired_at, reason) \
             VALUES ('s', ?1, ?2, ?3, ?4, \
                     'PR #198 auto-fix: recorded before the column existed')",
            [SHA_OLD, kind, item, fired_at.as_str()],
        )
        .expect("insert a pre-binding_scoped event row");
}

/// Reopening a database that reports schema version 17 must add
/// `binding_scoped`, so the wake-up write that names it records the item instead
/// of failing on a missing column.
#[test]
fn test_binding_scoped_wakeups_survive_upgrading_a_database_that_lacked_it() {
    let path = db_path("reopen");

    {
        let storage = Storage::open(&path).expect("open");
        storage
            .create_session("s", "/work/project")
            .expect("create session");
        storage
            .set_session_request(&request())
            .expect("bind request");
        assert!(storage.set_session_autofix("s", true).expect("autofix on"));
    }

    // The shape the 17 release left, plus the rows it recorded while it ran:
    // one review item and one CI item at a commit the branch has moved past.
    {
        let legacy = Storage::open(&path).expect("reopen to rewind");
        rewind_to_pre_binding_scoped(&legacy);
        insert_legacy_event(&legacy, "review", "comment:700", AGED_DAYS);
        insert_legacy_event(&legacy, "ci", "check:700", AGED_DAYS);
    }

    // Reopening must take the migration path; the fast path only runs for a
    // database that already reports the current `SCHEMA_VERSION`.
    let storage = Storage::open(&path).expect("migrate");

    {
        let guard = storage.conn_lock_for_test().expect("lock");
        let present: i64 = guard
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('autofix_events') \
                 WHERE name = 'binding_scoped'",
                [],
                |r| r.get(0),
            )
            .expect("probe binding_scoped");
        assert_eq!(present, 1, "the migration must re-create `binding_scoped`");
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

        // A row the old release wrote carries no scope of its own, so the
        // migration infers it from the kind. The review identity has to live for
        // the binding; the CI one only ever covered its own commit.
        let scope_of = |kind: &str, item: &str| -> i64 {
            guard
                .query_row(
                    "SELECT binding_scoped FROM autofix_events \
                     WHERE kind = ?1 AND item_id = ?2",
                    [kind, item],
                    |r| r.get(0),
                )
                .expect("probe the row's scope")
        };
        assert_eq!(
            scope_of("review", "comment:700"),
            1,
            "a review item recorded before the column existed must dedup for the \
             life of the binding"
        );
        assert_eq!(
            scope_of("ci", "check:700"),
            0,
            "a CI item stays tied to its own commit"
        );
    }

    // The review kind is binding-scoped: the write names `binding_scoped` and
    // the read that decides it names it too, so both prove the column is back.
    assert_eq!(
        storage
            .record_autofix_wakeup(
                &request(),
                SHA_A,
                "review",
                &note("comment:501"),
                "PR #198 auto-fix: new review comments or discussion notes (attempt 1/3)",
                DedupScope::Ever,
            )
            .expect("record the review wake-up"),
        note("comment:501"),
        "a review wake-up records on the migrated table"
    );
    assert!(
        storage
            .new_autofix_items("s", SHA_B, "review", &note("comment:501"), DedupScope::Ever)
            .expect("read the fresh items")
            .is_empty(),
        "the recorded review item still dedups across a new head commit"
    );

    // The CI kind is per-commit, so the same column has to serve the other
    // insert as well.
    assert_eq!(
        storage
            .record_autofix_wakeup(
                &request(),
                SHA_B,
                "ci",
                &note("check:1"),
                "PR #198 auto-fix: CI failed (attempt 1/3)",
                DedupScope::HeadCommit,
            )
            .expect("record the CI wake-up"),
        note("check:1"),
        "a CI wake-up records on the migrated table"
    );
    assert!(
        storage
            .record_autofix_wakeup(
                &request(),
                SHA_B,
                "ci",
                &note("check:1"),
                "PR #198 auto-fix: CI failed (attempt 2/3)",
                DedupScope::HeadCommit,
            )
            .expect("record the same item again")
            .is_empty(),
        "the per-commit item dedups on its own head commit"
    );

    // The prune reads the column to tell an identity that lives for the binding
    // from one that only covers a commit. One commit of history is kept, and
    // both commits recorded above are newer than the aged rows, so those rows are
    // left to the age rule: the review one survives on its scope alone, and the
    // CI one is dropped, which is what shows the prune actually ran.
    let (pruned, _) = storage
        .prune_autofix_history(chrono::Duration::days(30), 1)
        .expect("prune reads binding_scoped");
    assert!(pruned >= 1, "the aged CI row is prunable: {pruned} dropped");

    let remaining: Vec<(String, String)> = {
        let guard = storage.conn_lock_for_test().expect("lock");
        let mut stmt = guard
            .prepare(
                "SELECT kind, item_id FROM autofix_events \
                 WHERE head_sha = ?1 ORDER BY kind, item_id",
            )
            .expect("prepare");
        stmt.query_map([SHA_OLD], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query the aged commit")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect the aged commit's rows")
    };
    assert_eq!(
        remaining,
        vec![("review".to_string(), "comment:700".to_string())],
        "the binding-scoped identity outlives the age window; the per-commit one \
         does not"
    );

    let wakeups = storage
        .autofix_wakeups(&request(), 10)
        .expect("read the wake-ups");
    assert!(
        wakeups.iter().any(|wakeup| wakeup.kind == "review"),
        "the review wake-up is listed: {wakeups:?}"
    );
}

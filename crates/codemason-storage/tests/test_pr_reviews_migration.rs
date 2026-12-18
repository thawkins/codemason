//! Regression test for the `pr_reviews` table and [`SCHEMA_VERSION`].
//!
//! The table was added while `SCHEMA_VERSION` still said 23, so a database
//! written by that release takes `Storage::migrate`'s fast path and never
//! creates it; every review claim, finish and read then fails with `no such
//! table`. This test starts from that shape: no `pr_reviews`, version 23. It
//! then checks that reopening creates the table.
//!
//! The fixture lives under the git-ignored `target/temp/` tree.

use codemason_storage::{
    PrReviewClaimMode, PrReviewFinish, PrReviewState, SCHEMA_VERSION, Storage,
};

/// The `schema_version` of the release before `pr_reviews`. Frozen.
const PRE_PR_REVIEWS_VERSION: &str = "23";

#[test]
fn test_pr_reviews_created_on_a_version_23_database() {
    let dir = crate::test_temp_dir().expect("create fixture dir");
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "DROP TABLE pr_reviews;
                 UPDATE settings SET value = '{PRE_PR_REVIEWS_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a pre-pr_reviews schema");
    }

    let storage = Storage::open(&path).expect("reopen");
    let claim = storage
        .claim_pr_review(
            "github.com",
            "acme/widget",
            7,
            "head111",
            "anthropic/claude",
            PrReviewClaimMode::OnDemand,
        )
        .expect("the table exists after the upgrade")
        .expect("the review was claimed");
    assert!(
        storage
            .finish_pr_review(
                &claim,
                PrReviewFinish::Failed {
                    detail: "r".to_string(),
                },
            )
            .expect("finish")
    );
    assert_eq!(
        storage
            .last_pr_review("github.com", "acme/widget", 7)
            .expect("read")
            .expect("row")
            .state,
        PrReviewState::Failed
    );
    assert_ne!(SCHEMA_VERSION.to_string(), PRE_PR_REVIEWS_VERSION);
}

/// The `schema_version` of the release whose `pr_reviews` rows kept the
/// remote's spelling. Frozen.
const MIXED_CASE_VERSION: &str = "25";

#[test]
fn test_pr_reviews_mixed_case_rows_are_normalised_on_upgrade() {
    // Rows written before the key was lowercased hold the remote's spelling;
    // SQLite compares TEXT case-sensitively, so a lowercased lookup found
    // nothing and the pull request read as unreviewed.
    let dir = crate::test_temp_dir().expect("create fixture dir");
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "INSERT INTO pr_reviews \
                 (host, repo, number, head_sha, state, model, started_at) \
                 VALUES ('GitHub.com', 'Acme/Widget', 7, 'head111', 'posted', \
                         'anthropic/claude', '2026-01-01T00:00:00+00:00'); \
                 UPDATE settings SET value = '{MIXED_CASE_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a version-25 schema with a mixed-case row");
    }

    let storage = Storage::open(&path).expect("reopen");
    let row = storage
        .last_pr_review("github.com", "acme/widget", 7)
        .expect("read")
        .expect("the mixed-case row is found under the lowercased key");
    assert_eq!(row.state, PrReviewState::Posted);
    assert_eq!(row.host, "github.com");
    assert_eq!(row.repo, "acme/widget");
}

#[test]
fn test_pr_reviews_mixed_case_running_rows_leave_one_running() {
    // Two running rows differing only in case would collide on the partial
    // unique index once lowercased: the older is failed and the newest keeps
    // running, so the upgrade cannot fail on the index.
    let dir = crate::test_temp_dir().expect("create fixture dir");
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "INSERT INTO pr_reviews \
                 (host, repo, number, head_sha, state, model, started_at) \
                 VALUES ('GitHub.com', 'Acme/Widget', 7, 'head111', 'running', 'm', \
                         '2026-01-01T00:00:00+00:00'), \
                        ('github.com', 'acme/widget', 7, 'head222', 'running', 'm', \
                         '2026-01-02T00:00:00+00:00'); \
                 UPDATE settings SET value = '{MIXED_CASE_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a version-25 schema with two running rows");
    }

    let storage = Storage::open(&path).expect("reopen");
    let running = storage.running_pr_reviews().expect("running rows");
    assert_eq!(running.len(), 1, "{running:?}");
    assert_eq!(running[0].head_sha, "head222");
    assert_eq!(
        storage
            .last_pr_review("github.com", "acme/widget", 7)
            .expect("read")
            .expect("row")
            .state,
        PrReviewState::Running
    );
}

/// The `schema_version` of the release whose `pr_reviews` table had no `owner`
/// column. Frozen.
const PRE_OWNER_VERSION: &str = "26";

#[test]
fn test_pr_reviews_owner_column_added_on_upgrade() {
    // Version 27 records which process claimed a `running` review so a row left
    // behind by a process that died can be taken over at once (FR-017). A
    // version-26 database takes the fast path and keeps a table without the
    // column, so every claim insert naming it would fail; a row that existed
    // before the upgrade has an empty owner, which is judged by the abandonment
    // window alone.
    let dir = crate::test_temp_dir().expect("create fixture dir");
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "DROP TABLE pr_reviews;
                 CREATE TABLE pr_reviews (
                     host TEXT NOT NULL,
                     repo TEXT NOT NULL,
                     number INTEGER NOT NULL,
                     head_sha TEXT NOT NULL,
                     state TEXT NOT NULL,
                     model TEXT NOT NULL DEFAULT '',
                     review_id INTEGER,
                     findings INTEGER NOT NULL DEFAULT 0,
                     body_findings INTEGER NOT NULL DEFAULT 0,
                     detail TEXT NOT NULL DEFAULT '',
                     started_at TEXT NOT NULL,
                     finished_at TEXT,
                     PRIMARY KEY (host, repo, number, started_at)
                 );
                 CREATE UNIQUE INDEX idx_pr_reviews_running
                 ON pr_reviews(host, repo, number) WHERE state = 'running';
                 INSERT INTO pr_reviews \
                 (host, repo, number, head_sha, state, model, started_at) \
                 VALUES ('github.com', 'acme/widget', 7, 'head111', 'posted', 'm', \
                         '2026-01-01T00:00:00+00:00');
                 UPDATE settings SET value = '{PRE_OWNER_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a version-26 schema with a posted review");
    }

    let storage = Storage::open(&path).expect("reopen");
    let row = storage
        .last_pr_review("github.com", "acme/widget", 7)
        .expect("read")
        .expect("the posted row survives the upgrade");
    assert_eq!(row.state, PrReviewState::Posted);
    assert_eq!(
        row.owner, "",
        "a row written before owners has none recorded"
    );
    let claim = storage
        .claim_pr_review(
            "github.com",
            "acme/widget",
            8,
            "head222",
            "m",
            PrReviewClaimMode::OnDemand,
        )
        .expect("the claim writes the owner column")
        .expect("claimed");
    assert_eq!(claim.owner, codemason_storage::current_process_owner());
}

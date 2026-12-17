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

//! Integration tests for the `pr_reviews` storage API (spec `prreview` FR-012,
//! FR-017, FR-027, FR-029).
//!
//! The table is what makes the reviewer and Auto-fix agree on what has already
//! been reviewed: a claim is the only thing that stops two reviews of one pull
//! request running at once, and a recorded review is how Auto-fix tells the
//! reviewer's comments from the token user's own replies.

use std::sync::{Arc, Barrier};

use chrono::{Duration, Utc};
use codemason_storage::{
    PR_REVIEW_ABANDONED_AFTER_MINS, PrReview, PrReviewClaimMode, PrReviewFinish, PrReviewState,
    Storage,
};

const HOST: &str = "github.com";
const REPO: &str = "acme/widget";
const NUMBER: u64 = 7;
const MODEL: &str = "anthropic/claude";

/// Claims a review of `number` that must succeed.
fn claim(storage: &Storage, number: u64, mode: PrReviewClaimMode) -> PrReview {
    storage
        .claim_pr_review(HOST, REPO, number, "head111", MODEL, mode)
        .expect("claim")
        .expect("the review was claimed")
}

/// `number` as the SQLite key the queries bind.
fn key(number: u64) -> i64 {
    i64::try_from(number).expect("the pull request number fits in an i64")
}

#[test]
fn test_process_owner_identity_is_four_colon_free_parts() {
    // host:user:pid:start - the format is split on ':', so no component may
    // carry one (on Windows a uid's Debug output does: `Sid { sid: [...] }`,
    // which once broke every Windows owner check).
    let owner = codemason_storage::current_process_owner();
    let parts: Vec<&str> = owner.split(':').collect();
    assert_eq!(parts.len(), 4, "host:user:pid:start, got {owner}");
    assert!(!parts[0].is_empty(), "the host is named: {owner}");
    assert!(!parts[1].is_empty(), "the user is named: {owner}");
    assert_eq!(parts[2], std::process::id().to_string(), "{owner}");
    assert!(
        parts[3].parse::<u64>().is_ok_and(|secs| secs > 0),
        "the start time is an epoch second: {owner}"
    );
}

#[test]
fn test_claim_finish_and_read_round_trip() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    assert_eq!(
        storage.last_pr_review(HOST, REPO, NUMBER).expect("read"),
        None,
        "a pull request that was never reviewed has no row"
    );
    assert_eq!(
        storage
            .recorded_review_ids(HOST, REPO, NUMBER)
            .expect("ids"),
        Vec::<u64>::new(),
        "a pull request that was never reviewed has no recorded review"
    );

    let first = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert_eq!(first.state, PrReviewState::Running);
    assert_eq!(first.host, HOST);
    assert_eq!(first.repo, REPO);
    assert_eq!(first.number, NUMBER);
    assert_eq!(first.head_sha, "head111");
    assert_eq!(first.model, MODEL);
    assert_eq!(first.review_id, None);
    assert_eq!(first.findings, 0);
    assert_eq!(first.body_findings, 0);
    assert_eq!(first.detail, "");
    assert_ne!(first.started_at, "");
    assert_eq!(first.finished_at, None);

    // While the review is running, a second claim of the same pull request is
    // refused (FR-017).
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head111",
                MODEL,
                PrReviewClaimMode::OnDemand
            )
            .expect("claim")
            .is_none(),
        "a running review refuses a second claim"
    );

    let detail = "https://github.com/acme/widget/pull/7#pullrequestreview-101".to_string();
    assert!(
        storage
            .finish_pr_review(
                &first,
                PrReviewFinish::Posted {
                    review_id: 101,
                    findings: 3,
                    body_findings: 1,
                    detail: detail.clone(),
                },
            )
            .expect("finish"),
        "the running row is updated"
    );

    let row = storage
        .last_pr_review(HOST, REPO, NUMBER)
        .expect("read")
        .expect("the row exists");
    assert_eq!(row.state, PrReviewState::Posted);
    assert_eq!(row.head_sha, "head111");
    assert_eq!(row.model, MODEL);
    assert_eq!(row.review_id, Some(101));
    assert_eq!(row.findings, 3);
    assert_eq!(row.body_findings, 1);
    assert_eq!(row.detail, detail);
    assert!(row.finished_at.is_some());
    assert_eq!(row.started_at, first.started_at);
    assert_eq!(
        storage
            .recorded_review_ids(HOST, REPO, NUMBER)
            .expect("ids"),
        vec![101]
    );

    // Finishing the same claim again changes nothing: the row is no longer
    // running, so a late finish cannot rewrite the posted record.
    assert!(
        !storage
            .finish_pr_review(
                &first,
                PrReviewFinish::Failed {
                    detail: "late".to_string(),
                },
            )
            .expect("finish"),
        "a posted row is not updated again"
    );
    assert_eq!(
        storage
            .last_pr_review(HOST, REPO, NUMBER)
            .expect("read")
            .expect("row")
            .state,
        PrReviewState::Posted
    );

    // A later review of the same pull request is its own row, and the earlier
    // review's id is still returned after it (FR-029).
    std::thread::sleep(std::time::Duration::from_millis(2));
    let second = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        storage
            .finish_pr_review(
                &second,
                PrReviewFinish::Posted {
                    review_id: 202,
                    findings: 0,
                    body_findings: 0,
                    detail: "https://github.com/acme/widget/pull/7#pullrequestreview-202"
                        .to_string(),
                },
            )
            .expect("finish")
    );
    assert_eq!(
        storage
            .recorded_review_ids(HOST, REPO, NUMBER)
            .expect("ids"),
        vec![101, 202],
        "an earlier review's id survives a later one"
    );
    assert_eq!(
        storage
            .last_pr_review(HOST, REPO, NUMBER)
            .expect("read")
            .expect("row")
            .review_id,
        Some(202),
        "the latest review is the later one"
    );
}

#[test]
fn test_automatic_review_runs_once_per_pull_request() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let first = claim(&storage, NUMBER, PrReviewClaimMode::Automatic);
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head111",
                MODEL,
                PrReviewClaimMode::Automatic
            )
            .expect("claim")
            .is_none(),
        "an automatic review does not start while one is running"
    );

    // A failed automatic review is recorded and still stops the next automatic
    // attempt (FR-027).
    assert!(
        storage
            .finish_pr_review(
                &first,
                PrReviewFinish::Failed {
                    detail: "provider `x` is not configured".to_string(),
                },
            )
            .expect("finish")
    );
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::Automatic
            )
            .expect("claim")
            .is_none(),
        "a failed automatic review is not retried automatically"
    );
    let row = storage
        .last_pr_review(HOST, REPO, NUMBER)
        .expect("read")
        .expect("row");
    assert_eq!(row.state, PrReviewState::Failed);
    assert_eq!(row.detail, "provider `x` is not configured");
    assert!(row.review_id.is_none());
    assert!(row.finished_at.is_some());
    assert!(
        storage
            .recorded_review_ids(HOST, REPO, NUMBER)
            .expect("ids")
            .is_empty(),
        "a failed review posted no comments to match"
    );

    // `/review` can still try again after the automatic one failed.
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::OnDemand
            )
            .expect("claim")
            .is_some(),
        "the user may retry an automatic review that failed"
    );

    // Another pull request is its own record.
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER + 1,
                "head333",
                MODEL,
                PrReviewClaimMode::Automatic
            )
            .expect("claim")
            .is_some()
    );
}

#[test]
fn test_abandoned_running_review_is_taken_over_on_demand() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let stale = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);

    // A live running review is not taken over.
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::OnDemand
            )
            .expect("claim")
            .is_none(),
        "a running review younger than the window is live, not abandoned"
    );

    // Age the row past the window: this is what a process that died mid-review
    // leaves behind.
    let old = (Utc::now() - Duration::minutes(PR_REVIEW_ABANDONED_AFTER_MINS + 1)).to_rfc3339();
    {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute(
            "UPDATE pr_reviews SET started_at = ?1 \
             WHERE host = ?2 AND repo = ?3 AND number = ?4 AND started_at = ?5",
            rusqlite::params![old, HOST, REPO, key(NUMBER), stale.started_at],
        )
        .expect("age the running row");
    }

    let fresh = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        fresh.started_at > old,
        "the new review starts after the stale one"
    );

    // The stale row is now failed, with the abandonment reason recorded.
    let (state, detail, finished): (String, String, Option<String>) = {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.query_row(
            "SELECT state, detail, finished_at FROM pr_reviews \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 AND started_at = ?4",
            rusqlite::params![HOST, REPO, key(NUMBER), old],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("read the abandoned row")
    };
    assert_eq!(state, "failed");
    assert_eq!(detail, "abandoned: no result within 60 minutes");
    assert!(finished.is_some());

    // The abandoned claim can no longer finish the row, and the new review
    // stays running.
    assert!(
        !storage
            .finish_pr_review(
                &stale,
                PrReviewFinish::Posted {
                    review_id: 303,
                    findings: 0,
                    body_findings: 0,
                    detail: "late".to_string(),
                },
            )
            .expect("finish"),
        "an abandoned row is no longer running"
    );
    let row = storage
        .last_pr_review(HOST, REPO, NUMBER)
        .expect("read")
        .expect("row");
    assert_eq!(row.state, PrReviewState::Running);
    assert_eq!(row.started_at, fresh.started_at);
}

#[test]
fn test_two_concurrent_claims_have_one_winner() {
    let storage = Arc::new(Storage::open_in_memory().expect("open in-memory storage"));
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let storage = Arc::clone(&storage);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            storage
                .claim_pr_review(
                    HOST,
                    REPO,
                    NUMBER,
                    "head111",
                    MODEL,
                    PrReviewClaimMode::OnDemand,
                )
                .expect("claim")
                .is_some()
        }));
    }
    let winners = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .filter(|claimed| *claimed)
        .count();
    assert_eq!(winners, 1, "exactly one claim of the pull request wins");
}

#[test]
fn test_partial_unique_index_allows_only_one_running_review() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let _running = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    let conn = storage.conn_lock_for_test().expect("lock");

    // The index, not the claim's own check, is what decides a race between two
    // processes: a second running row for the same pull request is refused by
    // the database itself.
    let duplicate = conn.execute(
        "INSERT INTO pr_reviews (host, repo, number, head_sha, state, model, started_at) \
         VALUES (?1, ?2, ?3, 'head222', 'running', ?4, '2999-01-01T00:00:00+00:00')",
        rusqlite::params![HOST, REPO, key(NUMBER), MODEL],
    );
    assert!(
        duplicate.is_err(),
        "a second running row for one pull request violates the partial unique index"
    );

    // A finished row does not take the running slot.
    conn.execute(
        "INSERT INTO pr_reviews (host, repo, number, head_sha, state, model, started_at) \
         VALUES (?1, ?2, ?3, 'head000', 'failed', ?4, '2000-01-01T00:00:00+00:00')",
        rusqlite::params![HOST, REPO, key(NUMBER), MODEL],
    )
    .expect("a finished row of the same pull request is allowed");
}

#[test]
fn test_posted_pr_reviews_returns_only_posted_rows_oldest_first() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    // A failed review has no review on the forge, so it is not a recorded
    // review: it must not be returned as one.
    let failed = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        storage
            .finish_pr_review(
                &failed,
                PrReviewFinish::Failed {
                    detail: "model error".to_string(),
                },
            )
            .expect("finish")
    );
    assert!(
        storage
            .posted_pr_reviews(HOST, REPO, NUMBER)
            .expect("posted")
            .is_empty(),
        "a failed review is not a recorded review"
    );

    // Two posted reviews, oldest first, each carrying the body_findings count
    // Auto-fix uses to decide whether its body is a review item (FR-029).
    std::thread::sleep(std::time::Duration::from_millis(2));
    let first = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        storage
            .finish_pr_review(
                &first,
                PrReviewFinish::Posted {
                    review_id: 101,
                    findings: 3,
                    body_findings: 1,
                    detail: "https://github.com/acme/widget/pull/7#pullrequestreview-101"
                        .to_string(),
                },
            )
            .expect("finish")
    );
    std::thread::sleep(std::time::Duration::from_millis(2));
    let second = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        storage
            .finish_pr_review(
                &second,
                PrReviewFinish::Posted {
                    review_id: 202,
                    findings: 0,
                    body_findings: 0,
                    detail: "https://github.com/acme/widget/pull/7#pullrequestreview-202"
                        .to_string(),
                },
            )
            .expect("finish")
    );
    // A running review is not posted yet and stays out of the list.
    let _running = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);

    let posted = storage
        .posted_pr_reviews(HOST, REPO, NUMBER)
        .expect("posted");
    assert_eq!(
        posted
            .iter()
            .map(|r| (r.review_id, r.findings, r.body_findings))
            .collect::<Vec<_>>(),
        vec![(Some(101), 3, 1), (Some(202), 0, 0)],
        "only posted rows, oldest first, with their body_findings counts"
    );
}

#[test]
fn test_pr_review_key_is_case_insensitive() {
    // A pull request's project remote and its session binding can spell the
    // owner differently (`acme/Widget` against `acme/widget`); every write and
    // read keys on the lowercased pair, so either spelling finds the same row
    // (spec `prreview` FR-011, FR-012, FR-017).
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let claimed = storage
        .claim_pr_review(
            "GitHub.com",
            "Acme/Widget",
            NUMBER,
            "head111",
            MODEL,
            PrReviewClaimMode::Automatic,
        )
        .expect("claim")
        .expect("the review was claimed");
    assert_eq!(claimed.host, "github.com");
    assert_eq!(claimed.repo, "acme/widget");

    let last = storage
        .last_pr_review("GITHUB.COM", "ACME/WIDGET", NUMBER)
        .expect("read")
        .expect("the row is found under another spelling");
    assert_eq!(last.state, PrReviewState::Running);
    assert!(
        storage
            .claim_pr_review(
                "github.com",
                "acme/widget",
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::Automatic
            )
            .expect("claim")
            .is_none(),
        "an automatic claim finds the row another spelling recorded"
    );

    assert!(
        storage
            .finish_pr_review(
                &claimed,
                PrReviewFinish::Posted {
                    review_id: 9001,
                    findings: 1,
                    body_findings: 0,
                    detail: "https://github.com/acme/widget/pull/7#pullrequestreview-9001"
                        .to_string(),
                },
            )
            .expect("finish"),
        "the claim is finished under the spelling it was claimed with"
    );
    assert_eq!(
        storage
            .recorded_review_ids("GitHub.com", "acme/WIDGET", NUMBER)
            .expect("ids"),
        vec![9001],
        "the posted review is found under another spelling"
    );
    assert_eq!(
        storage
            .posted_pr_reviews("GITHUB.COM", "Acme/Widget", NUMBER)
            .expect("posted")
            .len(),
        1,
        "the recorded review is listed under another spelling"
    );
}

#[test]
fn test_start_pr_review_restarts_the_abandonment_window() {
    // FR-017, NFR-002: a review is claimed before it queues for the one-permit
    // semaphore, so its abandonment window must run from when it starts, not
    // from when it queued behind another review.
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let mut claimed = claim(&storage, NUMBER, PrReviewClaimMode::Automatic);
    let queued_at =
        (Utc::now() - Duration::minutes(PR_REVIEW_ABANDONED_AFTER_MINS + 5)).to_rfc3339();
    {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute(
            "UPDATE pr_reviews SET started_at = ?1 \
             WHERE host = ?2 AND repo = ?3 AND number = ?4 AND started_at = ?5",
            rusqlite::params![queued_at, HOST, REPO, key(NUMBER), claimed.started_at],
        )
        .expect("age the queued row");
    }
    claimed.started_at = queued_at.clone();

    assert!(
        storage.start_pr_review(&mut claimed).expect("start"),
        "the running row is recorded as started"
    );
    assert_ne!(
        claimed.started_at, queued_at,
        "the claim carries its new start time"
    );
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::OnDemand
            )
            .expect("claim")
            .is_none(),
        "a review that has just started is not taken over as abandoned"
    );
    assert!(
        storage
            .finish_pr_review(
                &claimed,
                PrReviewFinish::Posted {
                    review_id: 77,
                    findings: 0,
                    body_findings: 0,
                    detail: "https://github.com/acme/widget/pull/7#pullrequestreview-77"
                        .to_string(),
                },
            )
            .expect("finish"),
        "the row is finished under its new start time"
    );
}

/// Rewrites the owner recorded on a `running` row to `owner`.
fn set_owner(storage: &Storage, started_at: &str, owner: &str) {
    let conn = storage.conn_lock_for_test().expect("lock");
    conn.execute(
        "UPDATE pr_reviews SET owner = ?1 \
         WHERE host = ?2 AND repo = ?3 AND number = ?4 AND started_at = ?5",
        rusqlite::params![owner, HOST, REPO, key(NUMBER), started_at],
    )
    .expect("rewrite the owner");
}

/// The owner identity `claim` recorded, with its process start time replaced by
/// `start`: the same host, user and pid but a process that started at another
/// time is a reused pid, which is what a row left behind by a crashed review
/// looks like to a later process.
fn owner_with_start(claim: &PrReview, start: &str) -> String {
    let (prefix, _) = claim
        .owner
        .rsplit_once(':')
        .expect("the owner identity has a start time");
    format!("{prefix}:{start}")
}

/// The owner identity `claim` recorded, with its user replaced by `user`: the
/// same host, pid and start time but a process of another local user, which
/// this process may not be allowed to inspect (macOS `EPERM`, Linux `hidepid`).
fn owner_with_user(claim: &PrReview, user: &str) -> String {
    let parts: Vec<&str> = claim.owner.split(':').collect();
    assert_eq!(parts.len(), 4, "host:user:pid:start: {}", claim.owner);
    format!("{}:{user}:{}:{}", parts[0], parts[2], parts[3])
}

#[test]
fn test_review_owned_by_a_dead_process_is_taken_over_at_once() {
    // FR-017: a process that died mid-review (a crash or a kill) leaves its
    // running row behind; the owner it recorded says it is gone, so `/review`
    // takes the pull request over without waiting out the abandonment window.
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let stale = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        !stale.owner.is_empty(),
        "the claim records the process that made it"
    );
    set_owner(&storage, &stale.started_at, &owner_with_start(&stale, "1"));

    let fresh = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        fresh.started_at > stale.started_at,
        "the new review starts after the dead one"
    );
    assert_eq!(
        fresh.owner,
        codemason_storage::current_process_owner(),
        "the new claim records this process"
    );

    let conn = storage.conn_lock_for_test().expect("lock");
    let (state, detail, finished): (String, String, Option<String>) = conn
        .query_row(
            "SELECT state, detail, finished_at FROM pr_reviews \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 AND started_at = ?4",
            rusqlite::params![HOST, REPO, key(NUMBER), stale.started_at],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("read the abandoned row");
    assert_eq!(state, "failed");
    assert_eq!(detail, "abandoned: the process that ran it has ended");
    assert!(finished.is_some());
}

#[test]
fn test_review_owned_by_a_live_process_is_not_taken_over() {
    // The owner recorded by this process is alive, so a second on-demand claim
    // is still refused: FR-017 is not weakened for a running review.
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let running = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    assert!(
        codemason_storage::owner_is_alive(&running.owner).unwrap_or(true),
        "the test process's own owner identity is alive"
    );
    assert!(
        storage
            .claim_pr_review(
                HOST,
                REPO,
                NUMBER,
                "head222",
                MODEL,
                PrReviewClaimMode::OnDemand
            )
            .expect("claim")
            .is_none(),
        "a live review still refuses a second one"
    );
}

#[test]
fn test_review_is_abandoned_checks_the_owner_then_the_window() {
    let storage = Storage::open_in_memory().expect("open in-memory storage");
    let running = claim(&storage, NUMBER, PrReviewClaimMode::OnDemand);
    let now = Utc::now();

    assert!(!codemason_storage::review_is_abandoned(&running, now));
    let mut dead = running.clone();
    dead.owner = owner_with_start(&running, "1");
    assert!(
        codemason_storage::review_is_abandoned(&dead, now),
        "a row whose owner process is gone is abandoned at once"
    );

    // A row written before owners were recorded (empty), one naming another
    // host, and one owned by another local user are judged by the window alone:
    // an owner that cannot be checked is not guessed at. The other user's case
    // is the one an unprivileged read cannot tell from a dead pid.
    let mut unknown = running.clone();
    unknown.owner = String::new();
    assert!(!codemason_storage::review_is_abandoned(&unknown, now));
    unknown.owner = "some-other-host:1000:1:1".to_string();
    assert!(!codemason_storage::review_is_abandoned(&unknown, now));
    let other_user = owner_with_user(&running, "424242");
    assert_eq!(
        codemason_storage::owner_is_alive(&other_user),
        None,
        "another user's process is unknown, never gone"
    );
    unknown.owner = other_user;
    assert!(
        !codemason_storage::review_is_abandoned(&unknown, now),
        "another user's running review is not taken over on a guess"
    );
    unknown.started_at = (now - Duration::minutes(PR_REVIEW_ABANDONED_AFTER_MINS + 1)).to_rfc3339();
    assert!(
        codemason_storage::review_is_abandoned(&unknown, now),
        "a row past the window is abandoned even when its owner is unknown"
    );

    let mut posted = running.clone();
    posted.state = PrReviewState::Posted;
    posted.owner = owner_with_start(&running, "1");
    assert!(
        !codemason_storage::review_is_abandoned(&posted, now),
        "a finished review is never abandoned"
    );
}

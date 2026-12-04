//! Integration tests for the shared VCS error classifier (T-308).
//!
//! The single shape rule lives in `codemason_tools_vcs::vcs_error::classify_status`
//! and is used by both the GitHub and GitLab clients.

use codemason_tools_vcs::vcs_error::{VcsStatus, classify_status};

#[test]
fn test_classify_status_429_is_rate_limited() {
    assert_eq!(classify_status(429, None), VcsStatus::RateLimited);
    // A 429 is a rate limit regardless of any remaining-quota header.
    assert_eq!(classify_status(429, Some(100)), VcsStatus::RateLimited);
}

#[test]
fn test_classify_status_403_without_exhausted_quota_is_permission_denied() {
    // No header (GitLab sends none): permission denial.
    assert_eq!(classify_status(403, None), VcsStatus::PermissionDenied);
    // Quota still available: permission denial (ANTIPAT I-5).
    assert_eq!(
        classify_status(403, Some(5000)),
        VcsStatus::PermissionDenied
    );
}

#[test]
fn test_classify_status_403_with_exhausted_quota_is_rate_limited() {
    assert_eq!(classify_status(403, Some(0)), VcsStatus::RateLimited);
}

#[test]
fn test_classify_status_401_is_unauthorized() {
    assert_eq!(classify_status(401, None), VcsStatus::Unauthorized);
}

#[test]
fn test_classify_status_success_and_other_are_other() {
    assert_eq!(classify_status(200, None), VcsStatus::Other);
    assert_eq!(classify_status(404, None), VcsStatus::Other);
    assert_eq!(classify_status(500, None), VcsStatus::Other);
}

/// `Retry-After` is a plain number of seconds, and it wins over GitHub's own
/// reset epoch when both are present.
#[test]
fn test_retry_after_hint_reads_retry_after_seconds() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("retry-after", "120".parse().expect("header"));
    headers.insert("x-ratelimit-reset", "1700000000".parse().expect("header"));
    assert_eq!(
        codemason_tools_vcs::vcs_error::retry_after_hint(&headers),
        Some(std::time::Duration::from_secs(120))
    );
}

/// GitHub's `x-ratelimit-reset` is a Unix epoch, so it is only a wait once it
/// is turned against now.
#[test]
fn test_retry_after_hint_uses_a_future_reset_epoch() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-ratelimit-reset",
        (now + 90).to_string().parse().expect("header"),
    );
    let hint = codemason_tools_vcs::vcs_error::retry_after_hint(&headers).expect("a wait");
    assert!(
        hint.as_secs() >= 88 && hint.as_secs() <= 90,
        "the wait is the reset epoch less now: {hint:?}"
    );
}

/// A reset epoch already in the past is a reset that happened, not an
/// instruction to retry at once.
#[test]
fn test_retry_after_hint_ignores_a_past_reset_epoch() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ratelimit-reset", "1700000000".parse().expect("header"));
    assert_eq!(
        codemason_tools_vcs::vcs_error::retry_after_hint(&headers),
        None
    );
}

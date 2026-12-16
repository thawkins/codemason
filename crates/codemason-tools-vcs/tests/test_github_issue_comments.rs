//! Regression tests for `github_get_issue`'s comments section (F162).
//!
//! The heading must report the issue's real comment total (from the issue
//! object's `comments` count), not the size of the `per_page=10` page that was
//! fetched, and must say so when the list is truncated.

use codemason_tools_vcs::github::github_issues::render_issue_comments;
use serde_json::json;

fn comments(n: usize) -> Vec<serde_json::Value> {
    (0..n)
        .map(|i| {
            json!({
                "user": {"login": format!("user{i}")},
                "created_at": "2026-01-01T00:00:00Z",
                "body": format!("comment {i}")
            })
        })
        .collect()
}

#[test]
fn test_render_issue_comments_reports_real_total_and_truncation() {
    let page = comments(10);
    let md = render_issue_comments(25, &page);

    assert!(
        md.contains("## Comments (25, showing first 10)"),
        "heading must carry the issue's real total and say the list is cut: {md}"
    );
    assert!(md.contains("comment 0"), "{md}");
    assert!(md.contains("comment 9"), "{md}");
}

#[test]
fn test_render_issue_comments_no_truncation_when_all_shown() {
    let page = comments(3);
    let md = render_issue_comments(3, &page);

    assert!(md.contains("## Comments (3)\n"), "{md}");
    assert!(!md.contains("showing first"), "{md}");
}

#[test]
fn test_render_issue_comments_empty() {
    assert_eq!(render_issue_comments(0, &[]), "");
}

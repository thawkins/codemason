//! Tests for parsing GitHub `patch` values into commentable lines
//! (spec `prreview` FR-021, T-004).

use codemason_agent::pr_review::diff::FilePatch;

/// A two-hunk patch: the first hunk replaces one line and adds another, the
/// second replaces one line and deletes a trailing one.
fn multi_hunk_patch() -> &'static str {
    "@@ -10,3 +10,4 @@ fn first() {
 context ten
-old eleven
+new eleven
+new twelve
 context thirteen
@@ -40,3 +41,2 @@ fn second() {
 keep forty-one
-drop forty-two
+replacement forty-two
-drop forty-three
"
}

#[test]
fn test_pr_review_diff_parses_hunk_headers_and_line_numbers() {
    let patch = FilePatch::parse(multi_hunk_patch());
    assert_eq!(patch.hunks().len(), 2);

    let first = &patch.hunks()[0];
    assert_eq!(
        (
            first.old_start,
            first.old_count,
            first.new_start,
            first.new_count
        ),
        (10, 3, 10, 4)
    );
    let second = &patch.hunks()[1];
    assert_eq!(
        (
            second.old_start,
            second.old_count,
            second.new_start,
            second.new_count
        ),
        (40, 3, 41, 2)
    );
}

#[test]
fn test_pr_review_diff_added_and_context_lines_are_commentable() {
    let patch = FilePatch::parse(multi_hunk_patch());
    let first = &patch.hunks()[0];

    // context ten, new eleven, new twelve, context thirteen
    assert_eq!(first.commentable, vec![10, 11, 12, 13]);
    assert_eq!(first.commentable_bounds(), Some((10, 13)));
}

#[test]
fn test_pr_review_diff_deleted_line_is_not_commentable_and_does_not_advance() {
    let patch = FilePatch::parse(multi_hunk_patch());

    // `-old eleven` is old-file line 11 and does not advance the new-file
    // line number: the added line takes 11 and the next context line takes 12,
    // not 13. Hunk 1 therefore has four commentable lines for its five body
    // lines (one of which is deleted).
    assert_eq!(patch.hunks()[0].commentable.len(), 4);
    assert_eq!(patch.hunks()[0].commentable, vec![10, 11, 12, 13]);
    assert!(!patch.hunks()[0].contains_line(14));
    assert_eq!(patch.hunks()[0].commentable.last(), Some(&13));

    // The trailing deleted line of hunk 2 does not make line 43 commentable.
    let second = &patch.hunks()[1];
    assert_eq!(second.commentable, vec![41, 42]);
    assert!(!patch.is_commentable(43));
    assert!(!patch.is_commentable(40));
}

#[test]
fn test_pr_review_diff_commentable_lines_covers_every_hunk() {
    let patch = FilePatch::parse(multi_hunk_patch());
    let lines: Vec<u32> = patch.commentable_lines().collect();
    assert_eq!(lines, vec![10, 11, 12, 13, 41, 42]);
}

#[test]
fn test_pr_review_diff_new_file_is_commentable_from_line_one() {
    let patch = FilePatch::parse("@@ -0,0 +1,3 @@\n+one\n+two\n+three\n");
    assert_eq!(patch.hunks().len(), 1);
    let hunk = &patch.hunks()[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (0, 0, 1, 3)
    );
    assert_eq!(hunk.commentable, vec![1, 2, 3]);
}

#[test]
fn test_pr_review_diff_deleted_file_has_no_commentable_line() {
    let patch = FilePatch::parse("@@ -1,2 +0,0 @@\n-one\n-two\n");
    assert_eq!(patch.hunks().len(), 1);
    assert_eq!(patch.hunks()[0].commentable_bounds(), None);
    assert!(patch.commentable_lines().next().is_none());
    assert!(!patch.is_commentable(0));
    assert!(!patch.is_commentable(1));
    assert!(!patch.is_commentable(2));
}

#[test]
fn test_pr_review_diff_rename_with_no_patch_is_empty() {
    let patch = FilePatch::parse("");
    assert!(patch.is_empty());
    assert_eq!(patch.hunks().len(), 0);
    assert!(patch.commentable_lines().next().is_none());
    assert!(!patch.is_commentable(1));
    assert!(patch.hunk_for_line(1).is_none());
    assert!(!patch.is_commentable_range(1, 1));
    assert_eq!(patch, FilePatch::default());
}

#[test]
fn test_pr_review_diff_no_newline_marker_does_not_advance_line_numbers() {
    let patch = FilePatch::parse(
        "@@ -1,2 +1,3 @@\n line one\n-line two\n\\ No newline at end of file\n+line two\n+line three\n\\ No newline at end of file\n",
    );
    assert_eq!(patch.hunks().len(), 1);
    assert_eq!(patch.hunks()[0].commentable, vec![1, 2, 3]);
    assert!(!patch.is_commentable(4));
}

#[test]
fn test_pr_review_diff_ignores_file_headers_and_deleted_dashes_inside_hunk() {
    let patch = FilePatch::parse(concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "index 1234567..89abcde 100644\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -5,3 +5,3 @@\n",
        " keep five\n",
        "--- not a header\n",
        "+++ added line\n",
        " keep seven\n",
    ));
    assert_eq!(patch.hunks().len(), 1);
    assert_eq!(patch.hunks()[0].commentable, vec![5, 6, 7]);
}

#[test]
fn test_pr_review_diff_hunk_header_without_count_means_one_line() {
    let patch = FilePatch::parse("@@ -1 +1 @@\n-old\n+new\n");
    assert_eq!(patch.hunks().len(), 1);
    let hunk = &patch.hunks()[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (1, 1, 1, 1)
    );
    assert_eq!(hunk.commentable, vec![1]);
}

#[test]
fn test_pr_review_diff_crlf_line_endings_parse_the_same() {
    let patch = FilePatch::parse("@@ -10,3 +10,3 @@\r\n keep\r\n-old\r\n+new\r\n tail\r\n");
    assert_eq!(patch.hunks().len(), 1);
    assert_eq!(patch.hunks()[0].commentable, vec![10, 11, 12]);
}

#[test]
fn test_pr_review_diff_commentable_range_must_stay_inside_one_hunk() {
    let patch = FilePatch::parse(multi_hunk_patch());

    // Wholly inside hunk 1.
    assert!(patch.is_commentable_range(10, 13));
    assert!(patch.is_commentable_range(11, 12));
    assert!(patch.is_commentable_range(13, 13));
    // Wholly inside hunk 2.
    assert!(patch.is_commentable_range(41, 42));

    // Spanning the gap between the two hunks is refused.
    assert!(!patch.is_commentable_range(13, 41));
    assert!(!patch.is_commentable_range(10, 42));
    // Extends past a hunk or outside the patch.
    assert!(!patch.is_commentable_range(10, 14));
    assert!(!patch.is_commentable_range(42, 43));
    assert!(!patch.is_commentable_range(5, 5));
    // Malformed ranges.
    assert!(!patch.is_commentable_range(13, 10));
    assert!(!patch.is_commentable_range(0, 10));
}

#[test]
fn test_pr_review_diff_hunk_for_line_finds_the_owning_hunk() {
    let patch = FilePatch::parse(multi_hunk_patch());
    assert_eq!(patch.hunk_for_line(10), Some(&patch.hunks()[0]));
    assert_eq!(patch.hunk_for_line(12), Some(&patch.hunks()[0]));
    assert_eq!(patch.hunk_for_line(42), Some(&patch.hunks()[1]));
    assert!(patch.hunk_for_line(20).is_none());
}

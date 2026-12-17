//! Tests for composing the review body, inline comments and suggestion blocks
//! (spec `prreview` FR-003, FR-004, FR-006, FR-015, FR-021, FR-023, T-006).

use codemason_agent::pr_review::compose::{ChangedFile, clean_outgoing, compose_review};
use codemason_agent::pr_review::prompt::{Finding, ReviewAnswer, Severity};

const HEAD_SHA: &str = "abcdef1234567890abcdef1234567890abcdef12";

/// A two-hunk patch (`src/lib.rs`): hunk 1 comments on lines 10-13, hunk 2 on
/// lines 41-42. Line 43 is a deleted line and line 20 is in no hunk.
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

fn lib_rs() -> Vec<ChangedFile> {
    vec![ChangedFile {
        path: "src/lib.rs".to_string(),
        patch: multi_hunk_patch().to_string(),
    }]
}

fn finding(path: &str, line: u32, severity: Severity, body: &str) -> Finding {
    Finding {
        path: path.to_string(),
        start_line: None,
        line,
        severity,
        body: body.to_string(),
        suggestion: None,
    }
}

fn answer(findings: Vec<Finding>) -> ReviewAnswer {
    ReviewAnswer {
        summary: "Fixes the parser off-by-one.".to_string(),
        findings,
        not_reviewed: Vec::new(),
    }
}

#[test]
fn test_pr_review_compose_one_comment_per_finding_ordered_by_severity() {
    // 30 findings, several sharing a file and a line, given out of order.
    let severities = [
        Severity::Low,
        Severity::High,
        Severity::Medium,
        Severity::High,
        Severity::Low,
    ];
    let mut findings = Vec::new();
    for index in 0..30u32 {
        let severity = severities[(index as usize) % severities.len()];
        let line = if index % 3 == 0 { 11 } else { 41 + (index % 2) };
        findings.push(finding(
            "src/lib.rs",
            line,
            severity,
            &format!("finding number {index}"),
        ));
    }
    let composed = compose_review(&answer(findings), &lib_rs(), "ollama_cloud/model", HEAD_SHA);

    // Every finding is reported: no cap, and duplicates on one line stay
    // separate findings.
    assert_eq!(composed.findings, 30);
    assert_eq!(composed.body_findings, 0);
    assert_eq!(composed.comments.len(), 30);
    let same_line = composed
        .comments
        .iter()
        .filter(|comment| comment.path == "src/lib.rs" && comment.line == 11)
        .count();
    assert_eq!(same_line, 10);

    // Ordered high, then medium, then low, and the relative order of equal
    // severities is the model's.
    let severity_of = |body: &str| -> Severity {
        let index = body
            .strip_prefix("finding number ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|number| number.parse::<usize>().ok())
            .expect("a composed comment carries its finding number");
        severities[index % severities.len()]
    };
    let ranks: Vec<u8> = composed
        .comments
        .iter()
        .map(|comment| match severity_of(&comment.body) {
            Severity::High => 0,
            Severity::Medium => 1,
            Severity::Low => 2,
        })
        .collect();
    assert!(
        ranks.windows(2).all(|pair| pair[0] <= pair[1]),
        "ranks: {ranks:?}"
    );

    // Ordering within one severity follows the answer.
    let highs: Vec<_> = composed
        .comments
        .iter()
        .filter(|comment| severity_of(&comment.body) == Severity::High)
        .map(|comment| comment.body.clone())
        .collect();
    assert_eq!(highs[0], "finding number 1");
    assert_eq!(highs[1], "finding number 3");
}

#[test]
fn test_pr_review_compose_single_comment_review_at_head_commit() {
    let composed = compose_review(
        &answer(vec![finding(
            "src/lib.rs",
            11,
            Severity::High,
            "The parser drops the sign.",
        )]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    let payload = composed.to_json();
    assert_eq!(payload["event"], "COMMENT");
    assert_eq!(payload["commit_id"], HEAD_SHA);
    let body = payload["body"].as_str().expect("body is a string");
    assert!(body.contains("Fixes the parser off-by-one."));
    assert!(body.contains("Found 1 finding."));
    assert!(body.contains("ollama_cloud/qwen"));
    assert!(body.contains("abcdef1"));

    let comments = payload["comments"].as_array().expect("comments array");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0]["path"], "src/lib.rs");
    assert_eq!(comments[0]["line"], 11);
    assert_eq!(comments[0]["side"], "RIGHT");
    assert_eq!(comments[0]["body"], "The parser drops the sign.");
    assert!(comments[0].get("start_line").is_none());
    assert!(comments[0].get("start_side").is_none());
}

#[test]
fn test_pr_review_compose_review_with_no_findings_is_posted_and_says_so() {
    let composed = compose_review(
        &answer(Vec::new()),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    assert_eq!(composed.findings, 0);
    assert_eq!(composed.body_findings, 0);
    assert_eq!(composed.comments.len(), 0);
    assert!(composed.body.contains("No findings."));
    assert!(!composed.body.contains("Found "));

    let payload = composed.to_json();
    assert_eq!(payload["event"], "COMMENT");
    assert!(payload.get("comments").is_none());
}

#[test]
fn test_pr_review_compose_finding_outside_diff_reaches_body_only() {
    let findings = vec![
        // Deleted line 43: not in the new file.
        finding("src/lib.rs", 43, Severity::High, "Deleted line finding."),
        // Line 20 is between the two hunks.
        finding("src/lib.rs", 20, Severity::Medium, "Between hunks."),
        // A file the change never touched.
        finding("src/other.rs", 1, Severity::Low, "Other file finding."),
        // A commentable line stays inline.
        finding("src/lib.rs", 12, Severity::High, "Inline finding."),
    ];
    let composed = compose_review(&answer(findings), &lib_rs(), "ollama_cloud/qwen", HEAD_SHA);

    assert_eq!(composed.findings, 4);
    assert_eq!(composed.body_findings, 3);
    assert_eq!(composed.comments.len(), 1);
    assert_eq!(composed.comments[0].body, "Inline finding.");

    let body = &composed.body;
    assert!(body.contains("Found 4 findings."));
    assert!(body.contains("### Findings outside the diff (3)"));
    assert!(body.contains("#### `src/lib.rs`:43 (high)"));
    assert!(body.contains("Deleted line finding."));
    assert!(body.contains("#### `src/lib.rs`:20 (medium)"));
    assert!(body.contains("Between hunks."));
    assert!(body.contains("#### `src/other.rs`:1 (low)"));
    assert!(body.contains("Other file finding."));
    // The inline finding is not repeated in the body.
    assert!(!body.contains("Inline finding."));
}

#[test]
fn test_pr_review_compose_suggestion_block_keeps_backticks_inside_its_fence() {
    let mut replacement = finding(
        "src/lib.rs",
        11,
        Severity::High,
        "Use a checked conversion.",
    );
    replacement.suggestion = Some("let a = ```text\nlet b = 1;".to_string());

    let composed = compose_review(
        &answer(vec![replacement]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    let comment = &composed.comments[0];
    assert!(comment.body.starts_with("Use a checked conversion."));
    // Three backticks in the replacement need a fence of four.
    assert!(
        comment
            .body
            .contains("````suggestion\nlet a = ```text\nlet b = 1;\n````")
    );
    assert!(!comment.body.contains("\n```suggestion\n"));
}

#[test]
fn test_pr_review_compose_suggestion_for_range_in_one_hunk_sets_start_line() {
    let mut ranged = finding("src/lib.rs", 12, Severity::High, "Replace both lines.");
    ranged.start_line = Some(11);
    ranged.suggestion = Some("let x = 1;".to_string());

    let composed = compose_review(
        &answer(vec![ranged]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    let comment = &composed.comments[0];
    assert_eq!(comment.start_line, Some(11));
    assert_eq!(comment.start_side, Some("RIGHT"));
    assert!(comment.body.contains("```suggestion\nlet x = 1;\n```"));
    let payload = composed.to_json();
    let entry = &payload["comments"][0];
    assert_eq!(entry["start_line"], 11);
    assert_eq!(entry["start_side"], "RIGHT");
}

#[test]
fn test_pr_review_compose_suggestion_outside_one_hunk_is_dropped() {
    // Range 13..=41 spans both hunks: the suggestion cannot be applied, so it
    // is dropped while the comment keeps its text, anchored at line 41 alone.
    let mut spanning = finding("src/lib.rs", 41, Severity::Medium, "Fix both blocks.");
    spanning.start_line = Some(13);
    spanning.suggestion = Some("rewritten".to_string());

    let composed = compose_review(
        &answer(vec![spanning]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    let comment = &composed.comments[0];
    assert_eq!(comment.line, 41);
    assert_eq!(comment.start_line, None);
    assert_eq!(comment.start_side, None);
    assert_eq!(comment.body, "Fix both blocks.");
    assert!(!comment.body.contains("suggestion"));
    assert!(!comment.body.contains("rewritten"));
}

#[test]
fn test_pr_review_compose_mentions_are_inline_code_and_secrets_are_redacted() {
    let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
    let mut inline = finding(
        "src/lib.rs",
        11,
        Severity::High,
        &format!(
            "Ask @octocat: the key {token} is committed, mail user@example.com, see `@inside`."
        ),
    );
    inline.suggestion = Some("// @someone in the suggestion".to_string());
    let mut answer = answer(vec![inline]);
    answer.summary = "Reviewed with @reviewer.".to_string();

    let composed = compose_review(&answer, &lib_rs(), "ollama_cloud/qwen", HEAD_SHA);

    let comment = &composed.comments[0];
    // Each @name is inline code, an existing code span is not doubled, and an
    // email address (an alphanumeric before the @) is not a mention.
    assert!(comment.body.contains("`@octocat`"));
    assert!(!comment.body.contains(" @octocat"));
    assert!(comment.body.contains("`@inside`"));
    assert!(!comment.body.contains("``@inside``"));
    assert!(comment.body.contains("user@example.com"));
    // The secret is redacted everywhere, including in the replacement text.
    assert!(!comment.body.contains(token));
    assert!(
        !comment
            .body
            .contains("0123456789abcdefghijklmnopqrstuvwxyz")
    );
    // A mention inside the suggestion code fence is already code and stays
    // untouched so the replacement text is not corrupted.
    assert!(comment.body.contains("// @someone in the suggestion"));
    assert!(!comment.body.contains("`@someone`"));
    // The summary in the review body is cleaned too.
    assert!(composed.body.contains("Reviewed with `@reviewer`."));
    assert!(!composed.body.contains("with @reviewer"));
}

#[test]
fn test_pr_review_compose_names_files_not_reviewed_in_body() {
    let mut answer = answer(vec![finding("src/lib.rs", 11, Severity::Low, "Minor.")]);
    answer.not_reviewed = vec!["assets/logo.png".to_string(), "docs/guide.md".to_string()];

    let composed = compose_review(&answer, &lib_rs(), "ollama_cloud/qwen", HEAD_SHA);

    assert!(composed.body.contains("### Files not reviewed (2)"));
    assert!(composed.body.contains("- `assets/logo.png`"));
    assert!(composed.body.contains("- `docs/guide.md`"));
    assert_eq!(composed.findings, 1);
    assert_eq!(composed.body_findings, 0);
}

#[test]
fn test_pr_review_compose_inline_comment_only_when_anchor_line_is_commentable() {
    // A finding with a start_line on a deleted line, and an anchor line that
    // is commentable: the range is invalid so only `line` is used.
    let mut bad_start = finding("src/lib.rs", 42, Severity::Medium, "Keep this comment.");
    bad_start.start_line = Some(40);
    bad_start.suggestion = Some("x".to_string());

    let composed = compose_review(
        &answer(vec![bad_start]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );

    assert_eq!(composed.comments.len(), 1);
    assert_eq!(composed.comments[0].line, 42);
    assert_eq!(composed.comments[0].start_line, None);
    assert!(!composed.comments[0].body.contains("suggestion"));
}

/// FR-024: the body-only fallback carries every finding in the body and no
/// inline comments at all, so the second post cannot be rejected for a comment.
#[test]
fn test_pr_review_compose_body_only_review_moves_every_finding_into_the_body() {
    use codemason_agent::pr_review::compose::body_only_review;

    let mut range = finding("src/lib.rs", 11, Severity::High, "The off-by-one.");
    range.start_line = Some(10);
    let outside = finding("docs/guide.md", 3, Severity::Low, "A stale sentence.");
    let composed = compose_review(
        &answer(vec![
            range,
            finding("src/lib.rs", 42, Severity::Medium, "Rename this binding."),
            outside,
        ]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );
    assert_eq!(composed.comments.len(), 2);
    assert_eq!(composed.body_findings, 1);

    let fallback = body_only_review(&composed);

    assert_eq!(fallback.event, "COMMENT");
    assert_eq!(fallback.commit_id, HEAD_SHA);
    assert!(fallback.comments.is_empty(), "no inline comments are sent");
    assert_eq!(fallback.findings, 3, "every finding is still reported");
    assert_eq!(
        fallback.body_findings, 3,
        "every finding now sits in the body"
    );
    // The two findings that were inline are in the body under their headings,
    // the range as a range, and the finding outside the diff is kept.
    assert!(
        fallback.body.contains("`src/lib.rs`:10-11"),
        "{}",
        fallback.body
    );
    assert!(fallback.body.contains("The off-by-one."));
    assert!(
        fallback.body.contains("`src/lib.rs`:42"),
        "{}",
        fallback.body
    );
    assert!(fallback.body.contains("Rename this binding."));
    assert!(fallback.body.contains("`docs/guide.md`:3"));
    assert!(fallback.body.contains("A stale sentence."));
    // The model/commit footer still closes the body.
    assert!(
        fallback.body.trim_end().ends_with(&format!(
            "Model: `ollama_cloud/qwen` | Commit: `{}`",
            &HEAD_SHA[..7]
        )),
        "the footer stays last: {}",
        fallback.body
    );

    let json = fallback.to_json();
    assert!(
        json.get("comments").is_none(),
        "the fallback post carries no comments: {json}"
    );
    assert_eq!(json["body"], fallback.body.as_str());
    assert_eq!(json["event"], "COMMENT");
}

/// FR-024: a review that is already body only (no inline comments) is left
/// exactly as composed when it is re-posted.
#[test]
fn test_pr_review_compose_body_only_review_without_comments_is_unchanged() {
    use codemason_agent::pr_review::compose::body_only_review;

    let composed = compose_review(
        &answer(vec![finding(
            "docs/guide.md",
            3,
            Severity::Low,
            "A stale sentence.",
        )]),
        &lib_rs(),
        "ollama_cloud/qwen",
        HEAD_SHA,
    );
    assert!(
        composed.comments.is_empty(),
        "a finding outside the diff has no inline comment"
    );

    let fallback = body_only_review(&composed);
    assert_eq!(fallback, composed, "nothing is added to a body-only review");
}

#[test]
fn test_pr_review_compose_clean_outgoing_leaves_code_fences_alone() {
    let text = "Before @alice and `@bob`:\n```\n@carol\n```\nAfter @dave.";
    let cleaned = clean_outgoing(text);

    assert!(cleaned.starts_with("Before `@alice` and `@bob`:"));
    assert!(cleaned.contains("```\n@carol\n```"));
    assert!(cleaned.ends_with("After `@dave`."));
}

#[test]
fn test_pr_review_compose_clean_outgoing_wraps_mentions_after_an_unmatched_backtick() {
    // FR-006: a backtick run that nothing closes is literal text, not an open
    // code span, so a mention after it is still wrapped in code and notifies
    // nobody.
    let cleaned = clean_outgoing("Rename the `Foo type and ping @alice for review.");
    assert!(
        cleaned.ends_with("ping `@alice` for review."),
        "a mention after an unmatched backtick is wrapped: {cleaned}"
    );
}

#[test]
fn test_pr_review_compose_clean_outgoing_does_not_pair_backticks_across_paragraphs() {
    // A code span cannot cross a paragraph break (CommonMark), so the stray
    // backtick in the first paragraph is literal and must not pair with the
    // backtick that opens `foo` in the second - which used to leave the mention
    // between them unwrapped so GitHub still notified it (FR-006).
    let cleaned = clean_outgoing("The flag is `verbose.\n\nUse `foo` then ping @alice and `bar`.");
    assert!(
        cleaned.ends_with("ping `@alice` and `bar`."),
        "a mention between paragraphs is wrapped: {cleaned}"
    );
    assert!(
        cleaned.starts_with("The flag is `verbose.\n\nUse `foo` then ping `@alice`"),
        "the stray backtick stays literal: {cleaned}"
    );
}

#[test]
fn test_pr_review_compose_clean_outgoing_wraps_mentions_after_a_single_line_fence() {
    // A ``` ... ``` span on one line is an inline code span, not a fence block,
    // so the mention after it sits outside code and must be wrapped.
    let cleaned = clean_outgoing("```inline``` and ping @alice.");
    assert!(
        cleaned.ends_with("and ping `@alice`."),
        "a mention after a single-line fence is wrapped: {cleaned}"
    );
}

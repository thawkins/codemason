//! Review composition for pull-request reviews (spec `prreview` FR-003,
//! FR-004, FR-006, FR-015, FR-021, FR-023).
//!
//! The reviewing agent's parsed [`ReviewAnswer`] is turned here into the one
//! `COMMENT` review that is posted to GitHub: a summary body (what the change
//! does, the finding count, findings that could not be anchored inline, the
//! files not reviewed, the model and the short commit id) and one inline
//! comment per finding, ordered by severity. A finding whose path or line is
//! not a commentable line of the diff is listed in the body instead, because
//! one invalid line makes GitHub reject the whole review (FR-021). A
//! replacement that sits wholly inside one hunk becomes a GitHub suggestion
//! block (FR-015); anything posted is cleaned of secrets and `@name` mentions
//! so it notifies nobody (FR-006).
//!
//! The module is pure: values and strings in, a ready-to-post review out.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::sanitize::redact_secrets;

use super::diff::FilePatch;
use super::prompt::{Finding, ReviewAnswer, Severity};

/// The GitHub review event codemason posts: always `COMMENT` (FR-003).
pub const REVIEW_EVENT: &str = "COMMENT";

/// The side a review comment anchors to: the new version of the file.
pub const REVIEW_SIDE: &str = "RIGHT";

/// One changed file of the pull request: its repository-relative path and the
/// unified-diff `patch` GitHub returned for it (empty for a binary, renamed or
/// omitted file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Repository-relative path, as in the changed-files list.
    pub path: String,
    /// The `patch` value of the changed file.
    pub patch: String,
}

/// One inline review comment in the shape GitHub's review API takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineComment {
    /// Repository-relative path of the commented file.
    pub path: String,
    /// The line in the new version of the file the comment anchors to.
    pub line: u32,
    /// Anchor side, always [`REVIEW_SIDE`].
    pub side: &'static str,
    /// First line of a multi-line comment, when the finding spans lines inside
    /// one hunk.
    pub start_line: Option<u32>,
    /// Side of the first line, set with `start_line`.
    pub start_side: Option<&'static str>,
    /// The comment text, cleaned of secrets and mentions.
    pub body: String,
}

impl InlineComment {
    /// The comment as the `comments` entry GitHub's review API takes.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "path": self.path,
            "line": self.line,
            "side": self.side,
            "body": self.body,
        });
        if let (Some(start_line), Some(start_side)) = (self.start_line, self.start_side) {
            value["start_line"] = json!(start_line);
            value["start_side"] = json!(start_side);
        }
        value
    }
}

/// A composed pull-request review, ready to post as one `COMMENT` review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedReview {
    /// Commit the review was made against (`commit_id`).
    pub commit_id: String,
    /// Review event, always [`REVIEW_EVENT`] (FR-003).
    pub event: &'static str,
    /// The review summary body.
    pub body: String,
    /// One inline comment per finding that could be placed in the diff, in
    /// severity order.
    pub comments: Vec<InlineComment>,
    /// Every finding reported, placed inline or not (FR-004).
    pub findings: usize,
    /// Findings listed in the body only because they could not be placed in
    /// the diff (FR-021).
    pub body_findings: usize,
}

impl ComposedReview {
    /// The review as the JSON body of `POST /repos/{repo}/pulls/{n}/reviews`.
    ///
    /// The `comments` array is omitted when the review has no inline comments.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "commit_id": self.commit_id,
            "event": self.event,
            "body": self.body,
        });
        if !self.comments.is_empty() {
            value["comments"] =
                Value::Array(self.comments.iter().map(InlineComment::to_json).collect());
        }
        value
    }
}

/// Compose the review for a parsed answer against the changed files' patches.
///
/// Every finding of `answer` is reported: each finding whose path and line are
/// a commentable line of the diff becomes its own inline comment, ordered by
/// severity (most severe first), and the rest are listed in the body. Each
/// finding is sanitised for posting: secrets are redacted and `@name` mentions
/// become inline code (FR-006).
pub fn compose_review(
    answer: &ReviewAnswer,
    changed_files: &[ChangedFile],
    model: &str,
    head_sha: &str,
) -> ComposedReview {
    let patches: HashMap<&str, FilePatch> = changed_files
        .iter()
        .map(|file| (file.path.as_str(), FilePatch::parse(&file.patch)))
        .collect();

    // Most severe first (`Severity` declares High before Medium before Low, so
    // ordering it ascending puts High first); equal severities keep the
    // model's order because the sort is stable.
    let mut ordered: Vec<&Finding> = answer.findings.iter().collect();
    ordered.sort_by_key(|finding| finding.severity);

    let mut comments = Vec::new();
    let mut outside: Vec<&Finding> = Vec::new();

    for finding in ordered {
        let patch = patches.get(finding.path.as_str());
        if let Some(patch) = patch.filter(|patch| patch.is_commentable(finding.line)) {
            comments.push(compose_inline_comment(finding, patch));
        } else {
            outside.push(finding);
        }
    }

    let body = compose_body(answer, &outside, model, head_sha);
    ComposedReview {
        commit_id: head_sha.to_string(),
        event: REVIEW_EVENT,
        body,
        comments,
        findings: answer.findings.len(),
        body_findings: outside.len(),
    }
}

/// The review re-composed as a body-only review for the 422 fallback (FR-024).
///
/// GitHub refuses the whole review when one inline comment cannot be placed, so
/// the review is posted once more with every finding in the body and no
/// `comments` at all. Each inline comment keeps its `path:line` heading and its
/// text (a suggestion block included, as text), placed before the model/commit
/// footer [`compose_body`] appends. Every finding now sits in the body, so the
/// result reports all of them as body findings: Auto-fix wakes the session for a
/// recorded review's body holding findings (FR-029), which is the only way the
/// findings reach it when they are not inline comments.
pub fn body_only_review(review: &ComposedReview) -> ComposedReview {
    if review.comments.is_empty() {
        // Already body only: nothing is missing and no section is added.
        return review.clone();
    }
    let mut section = format!(
        "\n### Findings moved into the body ({})\n\n\
         GitHub rejected the inline comments of this review, so every finding is listed here \
         instead.\n",
        review.comments.len()
    );
    for comment in &review.comments {
        section.push_str(&format!(
            "\n#### {}\n\n{}\n",
            comment_heading(comment),
            comment.body.trim()
        ));
    }
    let body = match review.body.rfind("\n---\nModel:") {
        Some(footer) => {
            format!(
                "{}{section}{}",
                &review.body[..footer],
                &review.body[footer..]
            )
        }
        None => format!("{}{section}", review.body),
    };
    ComposedReview {
        commit_id: review.commit_id.clone(),
        event: review.event,
        body,
        comments: Vec::new(),
        findings: review.findings,
        body_findings: review.findings,
    }
}

/// The heading an inline comment takes when it is moved into the body: its
/// path as inline code and its line, or line range when it spanned lines.
fn comment_heading(comment: &InlineComment) -> String {
    let path = code_span(&redact_secrets(comment.path.trim()));
    match comment.start_line {
        Some(start) if start != comment.line => format!("{path}:{start}-{}", comment.line),
        _ => format!("{path}:{}", comment.line),
    }
}

/// Build the inline comment for a finding whose anchor line is in the diff.
fn compose_inline_comment(finding: &Finding, patch: &FilePatch) -> InlineComment {
    let start_line = valid_range_start(finding, patch);

    let mut body = clean_outgoing(finding.body.trim());
    if let (Some(suggestion), Some(_)) = (&finding.suggestion, start_line) {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&suggestion_block(suggestion));
    }

    InlineComment {
        path: finding.path.trim().to_string(),
        line: finding.line,
        side: REVIEW_SIDE,
        start_line: start_line.filter(|&start| start < finding.line),
        start_side: start_line
            .filter(|&start| start < finding.line)
            .map(|_| REVIEW_SIDE),
        body,
    }
}

/// The first line of the range a comment or suggestion covers, when that
/// range is well formed and wholly inside one hunk.
///
/// `Some(finding.line)` means a single-line range. `None` means a multi-line
/// range that is malformed or spans hunks: the comment anchors at `line`
/// alone and any suggestion is dropped (FR-015).
fn valid_range_start(finding: &Finding, patch: &FilePatch) -> Option<u32> {
    match finding.start_line {
        Some(start) if start == 0 || start > finding.line => None,
        Some(start) if start < finding.line => patch
            .is_commentable_range(start, finding.line)
            .then_some(start),
        _ => patch
            .is_commentable_range(finding.line, finding.line)
            .then_some(finding.line),
    }
}

/// Render a GitHub suggestion block for replacement text, with a fence longer
/// than any run of backticks in the replacement so the text cannot close it
/// (FR-015).
fn suggestion_block(suggestion: &str) -> String {
    let cleaned = redact_secrets(suggestion);
    let fence = "`".repeat(longest_backtick_run(&cleaned).max(2) + 1);
    let newline = if cleaned.ends_with('\n') { "" } else { "\n" };
    format!("{fence}suggestion\n{cleaned}{newline}{fence}")
}

/// Compose the summary body (FR-004, FR-006, FR-021, FR-023).
fn compose_body(
    answer: &ReviewAnswer,
    outside: &[&Finding],
    model: &str,
    head_sha: &str,
) -> String {
    let mut body = String::from("## Code review\n\n");
    let summary = clean_outgoing(answer.summary.trim());
    if !summary.is_empty() {
        body.push_str(&summary);
        body.push_str("\n\n");
    }

    match answer.findings.len() {
        0 => body.push_str("No findings.\n"),
        1 => body.push_str("Found 1 finding.\n"),
        count => body.push_str(&format!("Found {count} findings.\n")),
    }

    if !outside.is_empty() {
        body.push_str(&format!(
            "\n### Findings outside the diff ({})\n\n\
             These findings are on paths or lines that are not in the diff, so they are listed \
             here instead of as inline comments.\n",
            outside.len()
        ));
        for finding in outside {
            body.push_str(&format!(
                "\n#### {}:{} ({})\n\n{}\n",
                code_span(&redact_secrets(finding.path.trim())),
                finding.line,
                severity_name(finding.severity),
                clean_outgoing(finding.body.trim()),
            ));
        }
    }

    if !answer.not_reviewed.is_empty() {
        body.push_str(&format!(
            "\n### Files not reviewed ({})\n",
            answer.not_reviewed.len()
        ));
        for path in &answer.not_reviewed {
            let cleaned = redact_secrets(path.trim());
            let one_line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            body.push_str(&format!("\n- {}", code_span(&one_line)));
        }
        body.push('\n');
    }

    body.push_str(&format!(
        "\n---\nModel: {} | Commit: {}\n",
        code_span(&redact_secrets(model)),
        code_span(&short_commit(head_sha)),
    ));
    body
}

/// The lowercase severity name used in the review body.
fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}

/// The short (7-character) form of a commit id, or the whole value when it is
/// shorter or not ASCII.
fn short_commit(head_sha: &str) -> String {
    let head_sha = head_sha.trim();
    if head_sha.is_empty() {
        return "(unknown)".to_string();
    }
    head_sha
        .get(..7)
        .filter(|_| head_sha.is_char_boundary(7))
        .unwrap_or(head_sha)
        .to_string()
}

/// Clean text the reviewer posts to GitHub: redact secrets and render each
/// `@name` as inline code so it notifies nobody (FR-006).
///
/// Text already inside a code span or fenced code block is left alone: a
/// mention there does not notify, wrapping it would break the code, and the
/// fence keeps the fence-length rule of a suggestion block intact.
pub fn clean_outgoing(text: &str) -> String {
    let redacted = redact_secrets(text);
    wrap_mentions(&redacted)
}

/// Wrap each `@name` outside code in inline backticks.
///
/// A backtick run that no later run closes is literal text (CommonMark), so it
/// opens no code span: a stray backtick or a single-line ``` fence must not
/// leave every mention after it unwrapped (FR-006).
fn wrap_mentions(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut fence: Option<usize> = None;
    let mut inline: Option<usize> = None;
    let mut line_leading = true;

    while i < chars.len() {
        let ch = chars[i];

        if ch == '\n' {
            out.push('\n');
            i += 1;
            line_leading = true;
            continue;
        }

        if ch == '`' {
            let start = i;
            while i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            let run = i - start;
            if let Some(open) = fence {
                if line_leading && run >= open {
                    fence = None;
                }
            } else if let Some(open) = inline {
                if open == run {
                    inline = None;
                }
            } else if line_leading && run >= 3 && closing_fence_run(&chars, i, run) {
                fence = Some(run);
            } else if closing_inline_run(&chars, i, run) {
                inline = Some(run);
            }
            for c in &chars[start..i] {
                out.push(*c);
            }
            line_leading = false;
            continue;
        }

        if fence.is_some() || inline.is_some() {
            out.push(ch);
            i += 1;
            if ch != ' ' {
                line_leading = false;
            }
            continue;
        }

        if ch == ' ' && line_leading {
            out.push(ch);
            i += 1;
            continue;
        }

        if ch == '@' {
            let prev_allows = i == 0
                || !matches!(chars[i - 1], c if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' || c == '/');
            if prev_allows {
                let mut end = i + 1;
                while end < chars.len() && is_mention_char(chars[end]) {
                    end += 1;
                }
                while end > i + 1 && !chars[end - 1].is_alphanumeric() {
                    end -= 1;
                }
                if chars[i + 1..end].iter().any(|c| c.is_alphanumeric()) {
                    out.push('`');
                    for c in &chars[i..end] {
                        out.push(*c);
                    }
                    out.push('`');
                    i = end;
                    line_leading = false;
                    continue;
                }
            }
        }

        out.push(ch);
        i += 1;
        line_leading = false;
    }

    out
}

/// Whether a later run of exactly `len` backticks closes an inline code span
/// opened just before `from`.
///
/// A code span is closed by a run of the same length as the one that opened it
/// and cannot cross a paragraph break (CommonMark): a run with no such close in
/// its own paragraph is literal text. Stopping at a blank line is what keeps a
/// stray backtick in one paragraph from pairing with a backtick in the next and
/// leaving the mention between them unwrapped (FR-006).
fn closing_inline_run(chars: &[char], from: usize, len: usize) -> bool {
    let mut i = from;
    let mut newlines = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '`' {
            let start = i;
            while i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            if i - start == len {
                return true;
            }
            newlines = 0;
            continue;
        }
        if ch == '\n' {
            newlines += 1;
            if newlines >= 2 {
                // A blank line ends the paragraph: a code span cannot cross it.
                return false;
            }
        } else if ch != ' ' && ch != '\t' && ch != '\r' {
            newlines = 0;
        }
        i += 1;
    }
    false
}

/// Whether a later line-leading run of at least `len` backticks closes a fence
/// opened just before `from`.
///
/// `from` sits right after the opening run, part-way through its line, so only
/// the run at the start of a later line can close it.
fn closing_fence_run(chars: &[char], from: usize, len: usize) -> bool {
    let mut i = from;
    let mut line_leading = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            line_leading = true;
            i += 1;
            continue;
        }
        if ch == '`' {
            let start = i;
            while i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            if line_leading && i - start >= len {
                return true;
            }
            line_leading = false;
            continue;
        }
        if ch != ' ' {
            line_leading = false;
        }
        i += 1;
    }
    false
}

/// Whether `ch` may be part of an `@name` mention (user or `org/team`).
fn is_mention_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '-' || ch == '_' || ch == '/'
}

/// Render `text` as a Markdown inline code span, with a delimiter longer than
/// any backtick run inside it.
pub(crate) fn code_span(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text) + 1);
    let needs_space = text.starts_with('`')
        || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' '));
    if needs_space {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

/// The length of the longest run of consecutive backticks in `text`.
fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

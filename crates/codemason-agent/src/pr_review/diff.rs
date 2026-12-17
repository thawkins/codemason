//! Unified-diff hunk parsing for pull-request reviews (spec `prreview` FR-021).
//!
//! GitHub's pull-request files API returns each changed file as a unified
//! `patch` string. A review comment may only be anchored to an added (`+`) or
//! context (` `) line, addressed by its number in the new version of the file
//! (`side: RIGHT`); a deleted (`-`) line does not exist in the new file and is
//! never commentable. This module parses those patches into the hunks and
//! commentable line numbers that the review composer checks findings against,
//! so a finding outside the diff reaches the review body instead of a rejected
//! inline comment.
//!
//! The module is pure: a `patch` string goes in and values come out.

/// One hunk of a unified diff, with the new-file lines a comment may anchor to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchHunk {
    /// First line of the hunk in the old file (1-based; 0 when the old side is empty).
    pub old_start: u32,
    /// Number of old-file lines the hunk covers.
    pub old_count: u32,
    /// First line of the hunk in the new file (1-based; 0 when the new side is empty).
    pub new_start: u32,
    /// Number of new-file lines the hunk covers.
    pub new_count: u32,
    /// New-file lines inside this hunk that a comment may anchor to: added and
    /// context lines, ascending. Deleted lines are absent. The lines are
    /// consecutive, because every line that is not deleted advances the
    /// new-file line number.
    pub commentable: Vec<u32>,
}

impl PatchHunk {
    /// Whether `line` is a commentable line of this hunk.
    pub fn contains_line(&self, line: u32) -> bool {
        self.commentable.binary_search(&line).is_ok()
    }

    /// The first and last commentable new-file line of this hunk, or `None`
    /// when the hunk only deletes lines.
    pub fn commentable_bounds(&self) -> Option<(u32, u32)> {
        self.commentable
            .first()
            .zip(self.commentable.last())
            .map(|(&first, &last)| (first, last))
    }
}

/// A parsed `patch` value for one changed file: its hunks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilePatch {
    hunks: Vec<PatchHunk>,
}

impl FilePatch {
    /// Parse a unified-diff `patch` value.
    ///
    /// An empty string (a renamed, binary or omitted file carries no `patch`)
    /// parses to a patch with no hunks. Lines outside a hunk (file headers,
    /// mode changes, rename metadata) are ignored, and a malformed hunk is
    /// still parsed as far as its lines allow rather than failing.
    pub fn parse(patch: &str) -> Self {
        let mut hunks = Vec::new();
        let mut open: Option<HunkBuilder> = None;

        for raw in patch.lines() {
            let line = raw.strip_suffix('\r').unwrap_or(raw);

            if let Some(header) = parse_hunk_header(line) {
                if let Some(builder) = open.take() {
                    hunks.push(builder.finish());
                }
                open = Some(HunkBuilder::new(header));
                continue;
            }

            // A hunk that has consumed all the lines its header promises is
            // over: the next line may be a file header (`--- `/`+++ `) that
            // would otherwise look like a deleted or added line.
            if open.as_ref().is_some_and(HunkBuilder::is_full) {
                if let Some(builder) = open.take() {
                    hunks.push(builder.finish());
                }
                continue;
            }

            if let Some(builder) = open.as_mut() {
                builder.push_body_line(line);
            }
        }

        if let Some(builder) = open {
            hunks.push(builder.finish());
        }

        Self { hunks }
    }

    /// The hunks of the patch, in file order.
    pub fn hunks(&self) -> &[PatchHunk] {
        &self.hunks
    }

    /// Whether the patch has no hunks at all.
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    /// Every commentable new-file line, ascending across hunks.
    pub fn commentable_lines(&self) -> impl Iterator<Item = u32> + '_ {
        self.hunks
            .iter()
            .flat_map(|hunk| hunk.commentable.iter().copied())
    }

    /// Whether `line` is a commentable line of any hunk in the patch.
    pub fn is_commentable(&self, line: u32) -> bool {
        self.hunks.iter().any(|hunk| hunk.contains_line(line))
    }

    /// The hunk holding commentable line `line`, if any.
    pub fn hunk_for_line(&self, line: u32) -> Option<&PatchHunk> {
        self.hunks.iter().find(|hunk| hunk.contains_line(line))
    }

    /// Whether every line of `start_line..=end_line` is commentable and lies
    /// in one hunk, which is what a GitHub suggestion block requires
    /// (spec `prreview` FR-015).
    pub fn is_commentable_range(&self, start_line: u32, end_line: u32) -> bool {
        if start_line == 0 || start_line > end_line {
            return false;
        }
        self.hunks.iter().any(|hunk| {
            hunk.commentable_bounds()
                .is_some_and(|(first, last)| start_line >= first && end_line <= last)
        })
    }
}

/// The ranges from a `@@ -old +new @@` hunk header.
struct HunkHeader {
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
}

/// Parse a hunk header line `@@ -a,b +c,d @@ optional section`.
///
/// An omitted count means one line, as git writes it for a one-line range.
fn parse_hunk_header(line: &str) -> Option<HunkHeader> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_part, rest) = rest.split_once(" +")?;
    let (new_part, _) = rest.split_once(" @@")?;
    let (old_start, old_count) = parse_range(old_part)?;
    let (new_start, new_count) = parse_range(new_part)?;
    Some(HunkHeader {
        old_start,
        old_count,
        new_start,
        new_count,
    })
}

/// Parse a `<start>` or `<start>,<count>` range from a hunk header.
fn parse_range(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// Accumulates one hunk's body as its lines are read.
struct HunkBuilder {
    header: HunkHeader,
    old_seen: u32,
    new_seen: u32,
    commentable: Vec<u32>,
}

impl HunkBuilder {
    /// Start a hunk from its parsed header.
    fn new(header: HunkHeader) -> Self {
        Self {
            header,
            old_seen: 0,
            new_seen: 0,
            commentable: Vec::new(),
        }
    }

    /// Whether the hunk has taken every old and new line its header promised.
    fn is_full(&self) -> bool {
        self.old_seen >= self.header.old_count && self.new_seen >= self.header.new_count
    }

    /// Consume one body line: `+` adds and advances the new-file line number,
    /// ` ` (or a blank context line) is commentable and advances both,
    /// `-` deletes and advances only the old-file line number, and
    /// `\ No newline at end of file` advances neither.
    fn push_body_line(&mut self, line: &str) {
        match line.chars().next() {
            Some('+') => {
                self.new_seen += 1;
                self.record_new_line();
            }
            Some('-') => {
                self.old_seen += 1;
            }
            Some(' ') | None => {
                self.old_seen += 1;
                self.new_seen += 1;
                self.record_new_line();
            }
            // `\ No newline at end of file`, or anything unexpected: no line.
            _ => {}
        }
    }

    /// Record the new-file line number just consumed as commentable.
    fn record_new_line(&mut self) {
        // `new_seen` was incremented by the caller, so it is at least one.
        let line = self.header.new_start.saturating_add(self.new_seen - 1);
        if line > 0 && self.commentable.last() != Some(&line) {
            self.commentable.push(line);
        }
    }

    /// Finish the hunk.
    fn finish(self) -> PatchHunk {
        PatchHunk {
            old_start: self.header.old_start,
            old_count: self.header.old_count,
            new_start: self.header.new_start,
            new_count: self.header.new_count,
            commentable: self.commentable,
        }
    }
}

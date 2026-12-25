//! The `Finding N` references in the text of an analysis, kept in step with the
//! numbers its findings get.
//!
//! A model names a finding by its number: "builds on Finding 3 (grant rates)".
//! When findings are put in another order, dropped, or joined with those of
//! another part, a [`FindingNumbers`] says what each old number is now, and
//! rewrites the text. A reference to a finding that is gone keeps no number: the
//! bracketed remark after it stands in as its name.
//!
//! Citations (`[#N]`) are not finding numbers and are never touched.
//!
//! Depends on [`crate::diagram`] for the place of the dependency paragraph.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use super::AnalysisResult;

/// Words that can follow the number of a "finding 3" written small: "finding 3
/// shows". Before another word the number counts something, as in "kept finding
/// 3 errors a day".
const WORDS_AFTER_A_NUMBER: &str = "\
    about above addresses adds after again against agrees aligns alone also and answers applies \
    are argues as assumes at because before below both builds but by calls came can challenges \
    cites clarifies comes compares complements concerns concludes confirmed confirms conflicts \
    connects contains contradicts contrasts corroborates could covers demonstrates depends \
    describes did discusses documents does draws echoes emphasizes establishes examines expands \
    explains extends finds focuses for found frames from gives goes had has helps highlights \
    holds identified identifies if illustrates implies in includes indicates into is itself \
    justifies leads leaves led links lists makes may means measures might mirrors must names \
    needs not notes offers on only or overlaps plus points presents proves provides puts \
    qualifies quantifies raises recommends references refines reflects reinforces relates relies \
    remains reports requires responds rests reveals says sets shares should showed shows since \
    so stands states strengthens suggested suggests supplies supported supports takes tells than \
    that then through ties to tracks treats under undercuts underlines undermines underpins \
    underscores uses versus via vs warns warrants was weakens were when where which while who \
    will with within without would";

/// What stands for the only dependency of a finding when it names nothing.
const NO_DEPENDENCIES: &str = "No direct dependencies.";

/// The new number of every finding of a list, by its old one.
#[derive(Debug, Clone)]
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub), so keep pub(crate) and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
pub(crate) struct FindingNumbers {
    /// The old index of each finding kept, in the new order.
    order: Vec<usize>,
    /// By old index: the new number, or `None` for a finding that is dropped.
    new: Vec<Option<usize>>,
}

impl FindingNumbers {
    /// The numbers after `count` findings are put in the order of `order`, the
    /// old indices of those that are kept.
    pub(crate) fn of_order(order: Vec<usize>, count: usize) -> Self {
        let mut new = vec![None; count];
        for (at, old) in order.iter().enumerate() {
            new[*old] = Some(at + 1);
        }
        Self { order, new }
    }

    /// The numbers of `count` findings that come after `before` others.
    pub(super) fn after(before: usize, count: usize) -> Self {
        Self {
            order: (0..count).collect(),
            new: (1..=count).map(|number| Some(before + number)).collect(),
        }
    }

    /// The findings kept, in the new order, with the numbers in their text
    /// rewritten.
    pub(crate) fn apply_to_findings(&self, findings: &[String]) -> Vec<String> {
        self.order
            .iter()
            .filter_map(|old| Some(self.in_finding(findings.get(*old)?, *old)))
            .collect()
    }

    /// Rewrite the numbers in every section of `analysis` but its findings.
    pub(crate) fn apply_to_sections(&self, analysis: &mut AnalysisResult) {
        analysis.summary = self.in_text(&analysis.summary);
        let texts = analysis
            .top_implications
            .iter_mut()
            .chain(&mut analysis.open_questions)
            .chain(
                analysis
                    .cross_references
                    .iter_mut()
                    .map(|r| &mut r.relevance),
            );
        self.apply_to_texts(texts);
    }

    /// Rewrite the numbers in `texts`, which are no findings.
    pub(crate) fn apply_to_texts<'a>(&self, texts: impl IntoIterator<Item = &'a mut String>) {
        for text in texts {
            *text = self.in_text(text);
        }
    }

    /// `text`, which is no finding, with the new numbers.
    fn in_text(&self, text: &str) -> String {
        self.in_prose(text, None)
    }

    /// The finding at the old index `own` with the new numbers.
    fn in_finding(&self, text: &str, own: usize) -> String {
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        // Its own label is no reference to itself.
        if let Some(number) = label_re().captures(text).and_then(|label| label.get(1))
            && let Some(Some(new)) = self.new.get(own)
        {
            out.push_str(&text[..number.start()]);
            out.push_str(&new.to_string());
            from = number.end();
        }
        let body = &text[from..];
        let Some(depends) = crate::diagram::dependency_range(body) else {
            out.push_str(&self.in_prose(body, Some(own)));
            return out;
        };
        out.push_str(&self.in_prose(&body[..depends.start], Some(own)));
        out.push_str(&self.in_dependencies(&body[depends.clone()], own));
        out.push_str(&self.in_prose(&body[depends.end..], Some(own)));
        out
    }

    /// A dependency paragraph with the new numbers, without the entries that
    /// name no finding any more.
    fn in_dependencies(&self, text: &str, own: usize) -> String {
        let mut kept = String::with_capacity(text.len());
        let (mut dropped, mut dropped_last) = (false, false);
        for entry in entries(text) {
            let runs: Vec<Run> = runs(entry, true, self.new.len()).collect();
            let named = |run| self.shown(entry, run, Some(own), true).is_some();
            dropped_last = !runs.is_empty() && !runs.iter().any(named);
            dropped |= dropped_last;
            if !dropped_last {
                kept.push_str(&self.rewrite(entry, Some(own), true));
            }
        }
        if !dropped {
            return kept;
        }
        let before = &text[..text.len() - text.trim_start().len()];
        let after = &text[text.trim_end().len()..];
        let kept = kept.trim();
        if !kept.contains(char::is_alphanumeric) {
            return format!("{before}{NO_DEPENDENCIES}{after}");
        }
        let kept = if dropped_last && kept.ends_with(';') {
            format!("{}.", kept.trim_end_matches(';'))
        } else {
            kept.to_string()
        };
        format!("{before}{}{after}", capitalized(&kept))
    }

    /// Any other text with the new numbers.
    fn in_prose(&self, text: &str, own: Option<usize>) -> String {
        self.rewrite(text, own, false)
    }

    fn rewrite(&self, text: &str, own: Option<usize>, depends: bool) -> String {
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for run in runs(text, depends, self.new.len()) {
            let named = self.shown(text, &run, own, true);
            let before = &text[from..run.at.start];
            let opening = ["(", "(see ", "(See "]
                .iter()
                .find(|o| before.ends_with(**o));
            if let Some(opening) = opening
                && named.is_none()
                && text[run.at.end..].starts_with(')')
            {
                // "(Finding 9)" says nothing without its number.
                out.push_str(before[..before.len() - opening.len()].trim_end_matches(' '));
                from = run.at.end + 1;
                continue;
            }
            // An entry that also names a finding still there keeps all its words.
            let shown = named
                .filter(|_| depends)
                .or_else(|| self.shown(text, &run, own, false))
                .unwrap_or_default();
            out.push_str(before);
            if run.capital && starts_sentence(&text[..run.at.start]) {
                out.push_str(&capitalized(&shown));
            } else {
                out.push_str(&shown);
            }
            from = run.at.end;
        }
        out.push_str(&text[from..]);
        out
    }

    /// The words for `run` in `text`. Among dependencies, `depends`, a finding
    /// that is gone without a name is left out, and so is the text's own:
    /// `None` when nothing is left.
    fn shown(&self, text: &str, run: &Run, own: Option<usize>, depends: bool) -> Option<String> {
        if let Some(same) = self.renumbered(text, run, own) {
            return Some(same);
        }
        let mut parts: Vec<String> = Vec::new();
        let mut gone = 0;
        for item in &run.items {
            let remark = item.remark.clone().map(|remark| &text[remark]);
            let first_part = parts.len();
            let mut item_gone = 0;
            // What is past the list never was there.
            for number in item.first..=item.last.min(self.new.len().max(item.first)) {
                match self.new_number(number) {
                    _ if own.is_some_and(|own| number == own + 1) => {
                        if !depends {
                            parts.push("this finding".to_string());
                        }
                    }
                    Some(new) => parts.push(format!("Finding {new}")),
                    None => item_gone += 1,
                }
            }
            match (remark, parts.len() > first_part) {
                (Some(remark), true) => {
                    if let Some(last) = parts.last_mut() {
                        last.push_str(&format!(" ({remark})"));
                    }
                    gone += item_gone;
                }
                (Some(remark), false) if item_gone > 0 => parts.push(remark.to_string()),
                (Some(_) | None, _) => gone += item_gone,
            }
        }
        if gone > 0 && !depends {
            let words = if gone == 1 {
                "an omitted finding"
            } else {
                "omitted findings"
            };
            parts.push(words.to_string());
        }
        let last = parts.pop()?;
        if parts.is_empty() {
            return Some(last);
        }
        let joined = if text[run.at.clone()].contains(" or ") {
            "or"
        } else {
            "and"
        };
        Some(format!("{} {joined} {last}", parts.join(", ")))
    }

    /// `run` as it is written, with the new numbers in place of the old ones, or
    /// `None` when one is gone, is the text's own, or a range is no longer one.
    fn renumbered(&self, text: &str, run: &Run, own: Option<usize>) -> Option<String> {
        let mut out = String::new();
        let mut from = run.at.start;
        for item in &run.items {
            let new = self.new_number(item.first)?;
            let in_step = item.last <= self.new.len()
                && (item.first..=item.last).enumerate().all(|(step, number)| {
                    own.is_none_or(|own| number != own + 1)
                        && self.new_number(number) == Some(new + step)
                });
            if !in_step {
                return None;
            }
            out.push_str(&text[from..item.first_at.start]);
            out.push_str(&new.to_string());
            from = item.first_at.end;
            if let Some(last_at) = &item.last_at {
                out.push_str(&text[from..last_at.start]);
                out.push_str(&(new + item.last - item.first).to_string());
                from = last_at.end;
            }
        }
        out.push_str(&text[from..run.at.end]);
        Some(out)
    }

    fn new_number(&self, old: usize) -> Option<usize> {
        *self.new.get(old.checked_sub(1)?)?
    }
}

/// The numbers that `finding`, one of `count`, names, without the one of its own
/// label.
pub(super) fn named_in(finding: &str, count: usize) -> Vec<usize> {
    let label = label_re().captures(finding).and_then(|label| label.get(1));
    let body = &finding[label.map_or(0, |number| number.end())..];
    let depends = crate::diagram::dependency_range(body).unwrap_or(body.len()..body.len());
    let before = runs(&body[..depends.start], false, count);
    let within = runs(&body[depends.clone()], true, count);
    let after = runs(&body[depends.end..], false, count);
    before
        .chain(within)
        .chain(after)
        .flat_map(|run| run.items)
        .flat_map(|item| item.first..=item.last.min(count))
        .filter(|number| (1..=count).contains(number))
        .collect()
}

/// The references in `text`, in order, to findings of a list of `count`. All
/// that reads or rewrites a reference goes through here.
///
/// "Finding 3" is a reference before any word, unless it starts a sentence and
/// the number counts what follows: "Finding 3 suppliers took a year". The text
/// of `depends`, a dependency paragraph, holds no such sentence.
fn runs(text: &str, depends: bool, count: usize) -> impl Iterator<Item = Run> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let head = head_re().captures_at(text, from)?;
            let whole = head.get(0)?;
            from = whole.end();
            let (word, number) = (head.get(1)?, head.get(2)?);
            let capital = word.as_str().starts_with('F');
            let plural = is_plural(word.as_str());
            let Some(first) = item(text, number.range(), plural) else {
                continue;
            };
            let after = &text[first.end..];
            let counts = if !capital {
                counts_a_word(after)
            } else if depends || !starts_sentence(&text[..whole.start()]) {
                false
            } else {
                // A number past the list more likely counts than names.
                count_re().is_match(after) || (first.first > count && counts_a_word(after))
            };
            if counts {
                continue;
            }
            let run = joined(text, whole.start(), capital, first, plural, count);
            from = run.at.end;
            return Some(run);
        }
    })
}

/// The reference that starts with `first`, with those joined to it.
fn joined(
    text: &str,
    start: usize,
    capital: bool,
    first: Item,
    mut plural: bool,
    count: usize,
) -> Run {
    let mut end = first.end;
    let mut items = vec![first];
    while let Some(join) = join_re().find(&text[end..]) {
        let at = end + join.end();
        let next = if let Some(head) = head_re().captures(&text[at..])
            && let (Some(whole), Some(word), Some(number)) = (head.get(0), head.get(1), head.get(2))
            && whole.start() == 0
        {
            plural = is_plural(word.as_str());
            item(text, at + number.start()..at + number.end(), plural)
        } else if let Some(number) = bare_re().captures(&text[at..]).and_then(|n| n.get(1)) {
            // "Finding 3 and 4", but not "Finding 3 and 4 suppliers".
            item(text, at + number.start()..at + number.end(), plural)
                .filter(|next| next.first <= count && (plural || !counts_a_word(&text[next.end..])))
        } else {
            None
        };
        let Some(next) = next else {
            break;
        };
        end = next.end;
        items.push(next);
    }
    Run {
        at: start..end,
        capital,
        items,
    }
}

/// References that belong together: "Finding 1, Finding 3 (rates) and Finding 7"
/// or "Findings 1, 3 and 7".
struct Run {
    at: Range<usize>,
    /// Whether the first one is written "Finding".
    capital: bool,
    items: Vec<Item>,
}

/// One number of a [`Run`], or a range of them: "3-5".
struct Item {
    first: usize,
    /// As `first` when it is no range.
    last: usize,
    first_at: Range<usize>,
    /// The end of a range.
    last_at: Option<Range<usize>>,
    /// The words in brackets after it, when they can stand for the finding.
    remark: Option<Range<usize>>,
    end: usize,
}

/// The item of `text` whose number is at `at`, or `None` when the digits there
/// are part of something else: "3.5", "3%", "3-bedroom".
fn item(text: &str, at: Range<usize>, plural: bool) -> Option<Item> {
    let first: usize = text[at.clone()].parse().ok()?; // INTENTIONAL: too long for a number
    let (mut last, mut last_at, mut end) = (first, None, at.end);
    if plural
        && let Some(range) = range_re().captures(&text[end..]).and_then(|r| r.get(1))
        && let Ok(to) = range.as_str().parse::<usize>()
        && to > first
    {
        last = to;
        last_at = Some(end + range.start()..end + range.end());
        end += range.end();
    }
    if part_of_more_re().is_match(&text[end..]) {
        return None;
    }
    let remark = remark_re()
        .captures(&text[end..])
        .and_then(|remark| remark.get(1))
        .filter(|words| can_be_a_name(words.as_str()))
        .map(|words| end + words.start()..end + words.end());
    if let Some(remark) = &remark {
        end = remark.end + 1;
    }
    Some(Item {
        first,
        last,
        first_at: at,
        last_at,
        remark,
        end,
    })
}

/// Whether a bracketed remark can stand for a finding: it has a word, and holds
/// no reference of its own.
fn can_be_a_name(remark: &str) -> bool {
    remark.contains(char::is_alphabetic)
        && !remark.contains("[#")
        && !remark.to_lowercase().starts_with("see ")
        && !head_re().is_match(remark)
}

fn is_plural(word: &str) -> bool {
    word.ends_with(['s', 'S'])
}

/// Whether `after`, the text after a number, goes on with a word other than
/// [`WORDS_AFTER_A_NUMBER`], so that the number can count it.
fn counts_a_word(after: &str) -> bool {
    let next = after.trim_start_matches(' ');
    if next.len() == after.len() {
        return false;
    }
    let word: String = next.chars().take_while(|c| c.is_alphanumeric()).collect();
    let word = word.to_lowercase();
    !word.is_empty() && !WORDS_AFTER_A_NUMBER.split(' ').any(|known| known == word)
}

/// Whether what follows `before` starts a sentence, a line or a cell.
fn starts_sentence(before: &str) -> bool {
    let before = before.trim_end_matches([' ', '*', '_', '"', '\'', '-', '>', '#']);
    before.is_empty() || before.ends_with(['.', '!', '?', ':', ';', '\n', '(', '|'])
}

/// `text` with its first letter as a capital, when it starts with one.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The entries of a dependency paragraph, each with what ends it: a semicolon, a
/// full stop or a line break, outside brackets.
fn entries(text: &str) -> Vec<&str> {
    let mut entries = Vec::new();
    let (mut start, mut depth) = (0, 0usize);
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = match c {
            '(' | '[' => {
                depth += 1;
                false
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                false
            }
            '\n' => {
                depth = 0;
                true
            }
            ';' => depth == 0,
            '.' | '!' | '?' => {
                depth == 0 && chars.peek().is_none_or(|(_, next)| next.is_whitespace())
            }
            _ => false,
        };
        if ends {
            let end = at + c.len_utf8();
            entries.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        entries.push(&text[start..]);
    }
    entries
}

/// The regex `pattern`, compiled once into `cell`.
fn compiled(cell: &'static OnceLock<Regex>, pattern: &'static str) -> &'static Regex {
    // INVARIANT: the patterns are constants, so the call cannot fail at runtime.
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex")) // no-panic-ok: constant patterns
}

/// "Finding 3", "Findings 3", "finding #3".
fn head_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"(?i)\b(findings?)\s+#?(\d+)")
}

/// The label a finding can start with: "**Finding 3:**", "### Finding 3 - ".
fn label_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(
        &RE,
        concat!(
            r"^\s*(?:\d+\.\s+)?(?:#+\s*)?(?:\*\*Headline:\*\*\s*)?(?:\*\*)?",
            r"Finding\s+#?(\d+)\s*(?:\*\*|[:.](?:\s|\*)|[-\x{2013}\x{2014}]\s)",
        ),
    )
}

/// What joins two references.
fn join_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"^(?: ?, ?(?:(?:and|or|&) )?| (?:and|or|&) | ?/ ?)")
}

/// A number without the word before it.
fn bare_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"^#?(\d+)")
}

/// What the number before it counts: " suppliers", " new homes", " to 5 days". Of
/// the nouns, those that are as often a verb ("Finding 3 results from") are left
/// out: a wrong number does more harm than a missed count.
fn count_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(
        &RE,
        concat!(
            r"(?i)^ (?:(?:to|or) \d+ )?",
            r"(?:(?:additional|affordable|different|extra|good|local|more|new|other|separate",
            r"|similar|suitable) )?",
            r"(?:alternatives|articles|bugs|buildings|candidates|cities|clients|companies",
            r"|contractors|councils|countries|customers|days|defects|developers|employees",
            r"|engineers|errors|examples|families|files|firms|homes|hospitals|hours|houses",
            r"|households|installers|items|minutes|months|options|participants|people",
            r"|products|properties|providers|regions|respondents|schools|sites|staff",
            r"|suppliers|towns|users|vendors|volunteers|ways|weeks|workers|years",
            r"|hundred|thousand|million|billion|per ?cent)\b",
        ),
    )
}

/// The end of a range: "-5", or with an en dash.
fn range_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"^ ?[-\x{2013}] ?(\d+)")
}

/// A remark in brackets.
fn remark_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"^ ?\(([^()\n]+)\)")
}

/// What makes digits a part of something else than a finding's number.
fn part_of_more_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    compiled(&RE, r"^(?:\w|%|[.,]\d|[-\x{2013}]\w)")
}

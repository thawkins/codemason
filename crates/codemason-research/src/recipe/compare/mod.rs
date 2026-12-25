//! The comparison: which options, compared on what.
//!
//! - [`understand`](mod@understand) - reads the prompt and proposes the properties.
//! - [`discover`](mod@discover) - finds the options on the web and picks the list.
//! - [`cells`] - reads each option's values and settles them into cells.
//! - [`score`] - scores the cells, ranks the options and gets the verdict.
//! - [`render`] - writes the report body.
//! - [`run`](mod@run) - joins them into a run; its `research` part fills the
//!   cells.
//! - [`files`] - reads and writes the finished comparison.
//! - [`changes`] - what differs between two finished comparisons.
//!
//! An option is on the list only because the user or a page named it. Code
//! holds the model to that: [`names_in`] checks a name against the text it is
//! said to come from, and a pick can only point at a name found that way.
//!
//! A cell's value is one that a page states, with a quote that is checked the
//! same way.
//!
//! Depends on [`crate::recipe::model`] for the asks,
//! [`crate::recipe::evidence`] for quote-checked names and
//! [`crate::web_gatherer`] for the pages.

pub mod cells;
pub mod changes;
pub mod discover;
pub mod files;
pub mod render;
mod research;
pub mod run;
mod same;
pub mod score;
pub mod understand;

use crate::recipe::evidence::{clean_name, is_invisible, visible};
pub use crate::recipe::web::{
    OUTSIDE_SPAN, PAGES_FAILED, PAGES_READ, PAGES_REFUSED, RULES_UNREADABLE,
};
pub use cells::{
    Cell, CellState, choose, empty_properties, extract_page, resolve_conflicts, settle,
};
pub use changes::{CellChange, ComparisonChanges, RankingChange, comparison_changes};
pub use discover::{
    Candidate, Discovery, Pick, apply_picks, discover, needs_search, options_wanted, tally,
};
pub use files::{comparison_path, load_comparison, newest_comparison, newest_comparison_stamp};
pub use render::{render_cloaked_report, render_report, verdict_reasons};
pub use research::CELLS_FILLED;
pub use run::COMPARE_STAGES;
pub use same::merge_same;
pub use score::{
    BestFor, COMPARISON_VERSION, Comparison, ProsCons, Ranked, Reason, Verdict, cell_support,
    is_tie, option_support, rank, rank_text, score_cells, standing, summary_line, write_verdict,
};
pub use understand::{Brief, propose_properties, understand};

/// `name` as it is compared with other names: lower case, without spaces and
/// punctuation.
///
/// `+` and `#` stay, because they tell products apart: "Galaxy S24" is not
/// "Galaxy S24+", and "C#" is not "C++". A name of nothing but punctuation
/// keeps all of it, so only a blank name has an empty key.
#[must_use]
pub fn name_key(name: &str) -> String {
    let key: String = key_chars(name).map(|c| c.key).collect();
    if key.is_empty() {
        visible(name).to_lowercase().split_whitespace().collect()
    } else {
        key
    }
}

/// Whether `text` holds `name`, ignoring case, spacing and punctuation.
///
/// The name must be whole words of the text, so that "Golf" is not found in
/// "golfing". A plural "s" may follow a name that ends in a word of three
/// letters or more: "two Ford Pumas", but not "iPhone 5" in "iPhone 5s". A
/// longer version number is another name: "GPT-5" is not in "GPT-5.1".
///
/// A name of one or two ASCII characters means little without its case and
/// its surroundings, so it must stand alone as it is written: "Go" is in "Go
/// is fast" but not in "where to go", and "R" is not in "R&D".
#[must_use]
pub fn names_in(text: &str, name: &str) -> bool {
    find_name(text, name).is_some()
}

/// Where `text` first holds `name`, as [`names_in`] says, in bytes.
fn find_name(text: &str, name: &str) -> Option<usize> {
    name_spans(text, name).first().map(|span| span.start)
}

/// Every place where `text` holds `name`, as [`names_in`] says, in bytes. A
/// plural "s" is not part of the place.
fn name_spans(text: &str, name: &str) -> Vec<std::ops::Range<usize>> {
    let name: Vec<KeyChar> = key_chars(name).collect();
    let (Some(first), Some(last)) = (name.first(), name.last()) else {
        return Vec::new();
    };
    // Scripts without spaces have no word starts to go by.
    let (spaced_start, spaced_end) = (first.key.is_ascii(), last.key.is_ascii());
    let short = name.len() <= 2 && name.iter().all(|c| c.key.is_ascii());
    let last_word = name.iter().rposition(|c| c.starts).unwrap_or(0);
    let last_word = &name[last_word..];
    let has_plural = last_word.len() >= 3 && last_word.iter().all(|c| c.key.is_alphabetic());

    let chars: Vec<KeyChar> = key_chars(text).collect();
    let word_starts_at = |at: usize| chars.get(at).is_none_or(|c| c.starts);
    let found =
        chars
            .windows(name.len())
            .enumerate()
            .filter(|(at, window)| {
                let end = at + name.len();
                window.iter().zip(&name).all(|(c, wanted)| {
                    c.key == wanted.key && (!short || c.written == wanted.written)
                }) && (!spaced_start || word_starts_at(*at))
                    && (!spaced_end
                        || word_starts_at(end)
                        || (has_plural && chars[end].key == 's' && word_starts_at(end + 1)))
                    && (!short || stands_alone(text, window))
            });
    found
        .filter_map(|(_, window)| {
            let (first, last) = (window.first()?, window.last()?);
            Some(first.at..last.at + last.written.len_utf8())
        })
        .filter(|span| !goes_on_as_a_number(text, span.end))
        .collect()
}

/// Whether the number that ends at the byte `end` of `text` has a decimal part
/// after it: the "5" of "5.1".
fn goes_on_as_a_number(text: &str, end: usize) -> bool {
    let (before, after) = text.split_at(end);
    let mut after = after.chars().filter(|c| !is_invisible(*c));
    before.ends_with(|c: char| c.is_ascii_digit())
        && after.next() == Some('.')
        && after.next().is_some_and(|c| c.is_ascii_digit())
}

/// Which of `names` the text names, by index. A mention inside a longer listed
/// name is one of the longer name only: "Golf GTI" does not name a "Golf".
fn named_in(text: &str, names: &[&str]) -> std::collections::BTreeSet<usize> {
    let spans: Vec<(usize, std::ops::Range<usize>)> = names
        .iter()
        .enumerate()
        .flat_map(|(at, name)| name_spans(text, name).into_iter().map(move |s| (at, s)))
        .collect();
    let counts = |span: &std::ops::Range<usize>| {
        !spans.iter().any(|(_, longer)| {
            longer.start <= span.start && span.end <= longer.end && longer.len() > span.len()
        })
    };
    spans
        .iter()
        .filter(|(_, span)| counts(span))
        .map(|(at, _)| *at)
        .collect()
}

/// `text` with a `|` in the place of each of `names`, so that the numbers of a
/// name do not join those after it: "iPhone 15 256 GB".
fn without_names(text: &str, names: &[&str]) -> String {
    let mut spans: Vec<std::ops::Range<usize>> = names
        .iter()
        .flat_map(|name| name_spans(text, name))
        .collect();
    spans.sort_by_key(|span| span.start);
    let mut out = String::with_capacity(text.len());
    // Where the last name ends.
    let mut end = 0;
    for span in spans {
        if span.start >= end {
            out.push_str(&text[end..span.start]);
            out.push('|');
        }
        end = end.max(span.end);
    }
    out.push_str(&text[end..]);
    out
}

/// Whether `found`, a part of `text`, is not joined to a letter or digit by a
/// mark, as in "R&D", "don't" and "C-Class". A possessive "'s" is no such join.
fn stands_alone(text: &str, found: &[KeyChar]) -> bool {
    let joined = |mut outward: std::iter::Peekable<Box<dyn Iterator<Item = char> + '_>>| {
        outward
            .next_if(|c| matches!(c, '&' | '\'' | '\u{2019}' | '-' | '.' | '_' | '@'))
            .is_some()
            && outward.peek().is_some_and(|c| c.is_alphanumeric())
    };
    let (Some(first), Some(last)) = (found.first(), found.last()) else {
        return false;
    };
    let before = &text[..first.at];
    let after = &text[last.at + last.written.len_utf8()..];
    let possessive = ["'s", "\u{2019}s"].iter().any(|s| {
        after
            .strip_prefix(s)
            .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    });
    let before: Box<dyn Iterator<Item = char>> = Box::new(before.chars().rev());
    let outward: Box<dyn Iterator<Item = char>> = Box::new(after.chars());
    !joined(before.peekable()) && (possessive || !joined(outward.peekable()))
}

/// A character that counts in a name.
struct KeyChar {
    /// It in lower case, as names are compared.
    key: char,
    /// It as written.
    written: char,
    /// It starts a word.
    starts: bool,
    /// Where it is in the text, in bytes.
    at: usize,
}

/// The characters of `text` that count in a name.
fn key_chars(text: &str) -> impl Iterator<Item = KeyChar> + '_ {
    let mut starts = true;
    text.char_indices().flat_map(move |(at, written)| {
        let counts = written.is_alphanumeric() || matches!(written, '+' | '#');
        let word_start = counts && starts;
        // One that nobody sees ends no word.
        starts = !counts && (starts || !is_invisible(written));
        written
            .to_lowercase()
            .filter(move |_| counts)
            .enumerate()
            .map(move |(i, key)| KeyChar {
                key,
                written,
                starts: word_start && i == 0,
                at,
            })
    })
}

/// The first of each name in `names`, cleaned, in order. Names are the same
/// when their [`name_key`] is.
#[must_use]
pub fn distinct_names<'a>(names: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .map(|name| clean_name(name))
        .filter(|name| !name.is_empty() && seen.insert(name_key(name)))
        .collect()
}

//! What a tracker follows, and which found item is which earlier one.
//!
//! Depends on [`crate::recipe::evidence`] for the values and their comparison.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::Dates;
use super::snapshot::Edition;
use crate::recipe::evidence::{Evidence, same_value};

/// The most pages kept in [`TrackItem::evidence`], and the most entries in
/// [`TrackItem::overruled_endings`], [`Ending::undated`] and each list of
/// [`TrackItem::replaced_values`].
const MAX_PAGES: usize = 8;

/// The months, as titles write them.
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// One tracked item: a release, a price, a rule.
///
/// Read from a file, only the id, the title and the editions `first_seen` and
/// `last_confirmed` must be there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackItem {
    /// Its id, made by code from its first title. It is unique in the
    /// snapshot and never used as a file name.
    pub id: String,
    /// The title it was first found under. A later wording does not replace it.
    pub title: String,
    /// The recorded details by name, each with the page that first gave the
    /// value.
    #[serde(default)]
    pub details: BTreeMap<String, Evidence>,
    /// For a detail, the date (`YYYY-MM-DD`) of the latest page that gave the
    /// recorded value again, when that is later than the recorded page. The
    /// recorded evidence stays as it was, but an older page must not undo what
    /// a later one confirmed.
    #[serde(default)]
    pub detail_dates: BTreeMap<String, String>,
    /// For a detail recorded from a page without a date, the day
    /// (`YYYY-MM-DD`) of the edition that recorded it. A page dated on that day
    /// or before cannot change the value.
    #[serde(default)]
    pub detail_floors: BTreeMap<String, String>,
    /// For a detail, the values from pages without a date that another page
    /// replaced. Such a page does not count again while it gives that value
    /// and has no date. The latest 8 are kept.
    #[serde(default)]
    pub replaced_values: BTreeMap<String, Vec<ReplacedValue>>,
    /// It ended, was withdrawn or was replaced. An ended item stays in every
    /// later snapshot, so that it cannot come back as a new one.
    #[serde(default)]
    pub ended: bool,
    /// What says that it ended. `None` for a live item.
    #[serde(default)]
    pub ending: Option<Ending>,
    /// URLs of pages without a date that said it ended and were overruled by a
    /// page that reports it as live. Such a page does not count again while it
    /// has no date. The latest 8 are kept.
    #[serde(default)]
    pub overruled_endings: Vec<String>,
    /// Pages that report it as live, in the order they were first found, one
    /// entry for each URL. At most 8 are kept, always with one of the earliest
    /// day and one of the latest: a page whose day another one has goes first.
    /// Empty for an item that had already ended when it was first found.
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    /// The edition that added it.
    pub first_seen: Edition,
    /// The last edition in which a page reported it as live, or, for an item
    /// that had already ended when it was first found, the edition that added
    /// it.
    pub last_confirmed: Edition,
    /// The last edition in which a page about it counted or it was looked up
    /// again, whatever came of it. `None` when the file does not say.
    #[serde(default)]
    pub last_checked: Option<Edition>,
    /// How many times in a row it was looked up again and not confirmed.
    #[serde(default)]
    pub misses: u32,
}

/// A value that was replaced, and the page without a date that gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacedValue {
    /// The page's URL.
    pub url: String,
    /// The value.
    pub value: String,
}

/// The end of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    /// The page that says so. A later page that says it too replaces it.
    pub evidence: Evidence,
    /// The edition that recorded the end.
    pub edition: Edition,
    /// URLs of the pages without a date that said so, up to now. They go to
    /// [`TrackItem::overruled_endings`] when the item is back. The latest 8 are
    /// kept.
    #[serde(default)]
    pub undated: Vec<String>,
}

/// An item as one page reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The page's name for it, cleaned with
    /// [`clean_name`](crate::recipe::evidence::clean_name).
    pub title: String,
    /// The id of the earlier item the model says it is. Not checked yet.
    pub matches: Option<String>,
    /// The details the page gives, by the name the plan has for them.
    pub details: BTreeMap<String, Evidence>,
    /// The page says that it ended, was withdrawn or was replaced.
    pub ended: bool,
    /// The words that report it, or its end.
    pub evidence: Evidence,
}

/// The found items, told apart by [`match_items`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matched {
    /// Earlier items by id, in the snapshot's order, each with the pages that
    /// report it in the order they were found.
    pub known: Vec<(String, Vec<Found>)>,
    /// Reports that match no earlier item, in the order they were found. Those
    /// with the same title are one new item to [`compare`](super::compare).
    pub new: Vec<Found>,
}

/// Which earlier item each of `found` is.
///
/// Ended items are matched as live ones are. Titles are the same when they
/// differ at most in case, spacing and end punctuation. The rules, in order:
///
/// 1. A title that is the same as an earlier item's is that item, whatever the
///    model says. Several pages may do this.
/// 2. Any other title is the earlier item the model names, when there is one
///    with that id. An earlier item is given to one title this way, the first
///    that claims it. A match by rule 1 does not use this up.
/// 3. Everything else is new. An unknown id counts as none.
///
/// Rule 2 is about titles, not pages: once a title is given to an item, every
/// page with that title goes with it, also one for which the model named no
/// item or another one.
///
/// A title with nothing to compare, blank or only punctuation, is left out.
///
/// # Arguments
/// * `earlier` - the items of the last snapshot.
/// * `found` - what the pages of this run report, in the order found.
#[must_use]
pub fn match_items(earlier: &[TrackItem], mut found: Vec<Found>) -> Matched {
    // A title with nothing to compare is not even the same as itself.
    found.retain(|report| same_value(&report.title, &report.title));
    let by_title = |title: &str| earlier.iter().find(|item| same_value(&item.title, title));

    // The titles given to an item because the model named it, with its id.
    let mut claims: Vec<(&str, &str)> = Vec::new();
    for report in &found {
        let title = report.title.as_str();
        if by_title(title).is_some() || claims.iter().any(|(t, _)| same_value(t, title)) {
            continue;
        }
        if let Some(id) = report.matches.as_deref()
            && earlier.iter().any(|item| item.id == id)
            && !claims.iter().any(|(_, taken)| *taken == id)
        {
            claims.push((title, id));
        }
    }
    let targets: Vec<Option<String>> = found
        .iter()
        .map(|report| {
            let claim = claims.iter().find(|(t, _)| same_value(t, &report.title));
            by_title(&report.title)
                .map(|item| item.id.clone())
                .or_else(|| claim.map(|(_, id)| (*id).to_string()))
        })
        .collect();

    let mut known: BTreeMap<String, Vec<Found>> = BTreeMap::new();
    let mut new = Vec::new();
    for (report, target) in found.into_iter().zip(targets) {
        match target {
            Some(id) => known.entry(id).or_default().push(report),
            None => new.push(report),
        }
    }
    let known = earlier
        .iter()
        .filter_map(|item| known.remove_entry(&item.id))
        .collect();
    Matched { known, new }
}

/// Whether two titles are of different versions: each has a number that the
/// other lacks. "GPT-5" and "GPT-5.1" are, "Opus" and "Opus 5.6" or "GPT-5" and
/// "GPT-5 2026" are not.
///
/// Numbers are compared as whole version tokens, with the letters written onto
/// them: "4" is not "4o" or "4.1", and "A5" is not "B5". Only letters before a
/// number can be missing in one title: "GPT5" is "GPT-5", and "v2" is "2". A
/// date is one number, so "2026-01-12" is not "2026-12-01".
pub(super) fn other_version(one: &str, other: &str) -> bool {
    let (one, other) = (versions(one), versions(other));
    let lacks = |from: &[(String, String)], other: &[(String, String)]| {
        from.iter().any(|(letters, number)| {
            !other
                .iter()
                .any(|(l, n)| n == number && (l == letters || l.is_empty() || letters.is_empty()))
        })
    };
    lacks(&one, &other) && lacks(&other, &one)
}

/// The version tokens of `title` in lower case, each as the letters written
/// onto its front and the rest: "o3" is `("o", "3")`, "4o" is `("", "4o")`. A
/// date is one token, as [`date_at`] gives it.
fn versions(title: &str) -> Vec<(String, String)> {
    let title = title.to_lowercase();
    let mut words: Vec<Range<usize>> = Vec::new();
    for (at, c) in title.char_indices().filter(|(_, c)| c.is_alphanumeric()) {
        let end = at + c.len_utf8();
        match words.last_mut() {
            Some(word) if word.end == at => word.end = end,
            _ => words.push(at..end),
        }
    }
    let mut tokens = Vec::new();
    let mut words = words.as_slice();
    while let [first, rest @ ..] = words {
        if let Some(date) = date_at(&title, words) {
            tokens.push((String::new(), date));
            words = &words[3..];
            continue;
        }
        // "5.1" is one token.
        let (mut end, mut rest) = (first.end, rest);
        while let [next, after @ ..] = rest
            && &title[end..next.start] == "."
        {
            (end, rest) = (next.end, after);
        }
        let word = &title[first.start..end];
        if let Some(at) = word.find(char::is_numeric) {
            tokens.push((word[..at].to_string(), word[at..].to_string()));
        }
        words = rest;
    }
    tokens
}

/// The date that the first three of `words` in the lower-case `title` are, or
/// `None`: "2026-01-12", "2026/1/12" and "12 January 2026" are all "2026-1-12".
/// "12/1/2026" can be two dates, so it stays in the order it is written.
fn date_at(title: &str, words: &[Range<usize>]) -> Option<String> {
    let [a, b, c, ..] = words else {
        return None;
    };
    let gaps = [&title[a.end..b.start], &title[b.end..c.start]];
    let [a, b, c] = [a, b, c].map(|word| &title[word.clone()]);
    let digits = |word: &str| word.bytes().all(|c| c.is_ascii_digit());
    let year = |word: &str| (word.len() == 4 && digits(word)).then(|| word.to_string());
    let up_to = |word: &str, most: u32| {
        let short = word.len() <= 2 && digits(word);
        let number = word.parse().ok().filter(|_| short); // INTENTIONAL: not a number
        number.filter(|number| (1..=most).contains(number))
    };
    let joined = gaps[0] == gaps[1] && ["-", "/", "."].contains(&gaps[0]);
    if joined && let Some(year) = year(a) {
        return Some(format!("{year}-{}-{}", up_to(b, 12)?, up_to(c, 31)?));
    }
    let year = year(c)?;
    if joined && let (Some(first), Some(second)) = (up_to(a, 31), up_to(b, 31)) {
        return Some(format!("{first}-{second}-{year}"));
    }
    let (month, day) = match (month(a), month(b)) {
        (Some(month), _) => (month, b),
        (None, Some(month)) => (month, a),
        (None, None) => return None,
    };
    Some(format!("{year}-{month}-{}", up_to(day, 31)?))
}

/// The number of the month with the lower-case `name`, in full or as its first
/// three letters.
fn month(name: &str) -> Option<usize> {
    let at = MONTHS
        .iter()
        .position(|month| *month == name || (name.len() == 3 && month.starts_with(name)))?;
    Some(at + 1)
}

impl TrackItem {
    /// Whether `title` is of another version than this item: than its title, or
    /// than one of the wordings its pages have for it. So an "Opus" that a page
    /// calls "Opus 5.6" does not take "Opus 6" as well.
    pub(super) fn is_other_version(&self, title: &str) -> bool {
        let wordings = self.evidence.iter().map(|page| page.value.as_str());
        std::iter::once(self.title.as_str())
            .chain(wordings)
            .any(|known| other_version(known, title))
    }
}

/// Add `pages` to an item's evidence, as [`TrackItem::evidence`] says.
pub(super) fn add_pages<'a>(
    kept: &mut Vec<Evidence>,
    pages: impl Iterator<Item = &'a Evidence>,
    dates: Dates,
) {
    for page in pages {
        match kept.iter_mut().find(|k| k.url == page.url) {
            // The same page read again: a later date must not be lost.
            Some(k) if dates.page(page) >= dates.page(k) => *k = page.clone(),
            Some(_) => {}
            None => kept.push(page.clone()),
        }
    }
    while kept.len() > MAX_PAGES {
        let days: Vec<_> = kept.iter().map(|page| dates.page(page)).collect();
        let shared = |day: &Option<NaiveDate>| days.iter().filter(|d| *d == day).count() > 1;
        let (earliest, latest) = (days.iter().flatten().min(), days.iter().flatten().max());
        // One whose day another page has as well, then any that is not
        // the only one of the earliest or the latest day.
        let spare = days
            .iter()
            .position(|day| day.is_some() && shared(day))
            .or_else(|| {
                days.iter().position(|day| {
                    day.is_none() || (day.as_ref() != earliest && day.as_ref() != latest)
                })
            });
        let Some(spare) = spare else {
            break;
        };
        kept.remove(spare);
    }
}

/// Add what is known of overruled or replaced pages to `kept`, each once. The
/// latest [`MAX_PAGES`] stay.
pub(super) fn remember<T: PartialEq>(kept: &mut Vec<T>, pages: impl IntoIterator<Item = T>) {
    for page in pages {
        if !kept.contains(&page) {
            kept.push(page);
        }
    }
    let over = kept.len().saturating_sub(MAX_PAGES);
    kept.drain(..over);
}

/// An id for `title` that is not in `taken`: its ASCII letters and digits in
/// lower case, each other run of characters a `-`, then `-2`, `-3` and so on
/// when that is taken. A title without any is `item`.
pub(super) fn new_id(title: &str, taken: &BTreeSet<String>) -> String {
    let slug = title
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() { "item" } else { &slug };
    let mut id = slug.to_string();
    let mut number = 1;
    while taken.contains(&id) {
        number += 1;
        id = format!("{slug}-{number}");
    }
    id
}

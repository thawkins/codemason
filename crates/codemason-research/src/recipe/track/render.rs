//! The newsletter of a tracker, and its current view.
//!
//! Both are written by code from the finished lists and the snapshot. Every text
//! from a page, the user, the model or the snapshot file goes through
//! `markdown::page_text`, which is what keeps it text.
//!
//! A source is cited as `[#n]`, the form that export and the viewer read, and
//! `n` is its row in the references at the end. Sources are numbered in the
//! order they are first cited, each page once. The current view's numbers are
//! also those of `sources/web-<n>.md`: the run gives the item its sources in
//! the order of `current_sources`. A newsletter has its own numbers, because
//! it cites other pages, and its table is headed `## References`.
//!
//! Depends on [`super::diff`] and [`super::snapshot`] for what is written.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use chrono::{Datelike, NaiveDate};

use super::baseline::is_report_file;
use super::{Change, Changes, Edition, Newsletter, Snapshot, TrackItem, item_support, parse_day};
use crate::recipe::evidence::Evidence;
use crate::recipe::markdown::{page_text, put, references_table, web_address};
use crate::source::canonical_url;
use crate::source_age::AgeWindow;
use crate::support::{SiteType, TextPrint, support_line};

/// What a report says beside its lists, and how.
#[derive(Debug, Clone, Copy, Default)]
pub struct Extras<'a> {
    /// Plain sentences about the run: limits met, pages skipped.
    pub notes: &'a [String],
    /// `--url-cloak`: show every address defanged and none as a link.
    pub cloak: bool,
    /// The report the tracker was started from, when it was one.
    pub origin: Option<&'a Origin>,
    /// The site types of the edition, for [`render_update`]. The current view
    /// takes those of its snapshot.
    pub site_types: Option<&'a BTreeMap<String, SiteType>>,
    /// The wording of the pages that the run read, by [`canonical_url`], to tell
    /// copies of one text. A page that is not here is no copy of another.
    pub texts: Option<&'a BTreeMap<String, TextPrint>>,
}

/// For an edition whose site types are not given.
static NO_TYPES: BTreeMap<String, SiteType> = BTreeMap::new();

impl Extras<'_> {
    /// The line about how well the pages back `item`, when one does.
    fn support_of(
        &self,
        item: &TrackItem,
        site_types: &BTreeMap<String, SiteType>,
    ) -> Option<String> {
        let no_texts = BTreeMap::new();
        let texts = self.texts.unwrap_or(&no_texts);
        item_support(item, site_types, texts).map(|support| support_line(&support))
    }
}

/// The report a tracker was started from, as its editions name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The report's day, unless the snapshot was edited to hold none.
    pub day: Option<NaiveDate>,
    /// The report's file to link to, beside the edition. It must be a plain
    /// name that needs no escaping. `None` gives the line without a link.
    pub file: Option<String>,
    /// Some of the report's pages were read from texts that can be summaries.
    pub saved_texts: bool,
    /// The edition is compared with the report itself, not with a later one.
    pub compared: bool,
}

/// The start of the line that names the report.
const STARTED_FROM: &str = "Started from ";

impl Origin {
    /// `"Started from the standard report of 1 December 2026."`, with the report
    /// as a link when there is a file.
    fn line(&self) -> String {
        let (article, report) = match self.day {
            Some(day) => ("the", format!("standard report of {}", day_text(day))),
            None => ("a", "standard report".to_string()),
        };
        match &self.file {
            Some(file) => format!("{STARTED_FROM}{article} [{report}]({file})."),
            None => format!("{STARTED_FROM}{article} {report}."),
        }
    }
}

/// `text`, an edition, with the line that names the report as plain text: an
/// exported file is not beside the report.
pub(crate) fn without_origin_link(text: &str) -> String {
    let plain = |line: &str| {
        let (article, rest) = line.strip_prefix(STARTED_FROM)?.split_once(" [")?;
        let (report, file) = rest.strip_suffix(").")?.split_once("](")?;
        is_report_file(file).then(|| format!("{STARTED_FROM}{article} {report}."))
    };
    match text.lines().find_map(|line| Some((line, plain(line)?))) {
        Some((line, plain)) => text.replacen(line, &plain, 1),
        None => text.to_string(),
    }
}

/// The pages cited so far; `[#n]` is at `n - 1`.
struct Cited<'a> {
    sources: Vec<&'a Evidence>,
    cloak: bool,
}

impl<'a> Cited<'a> {
    fn new(cloak: bool) -> Self {
        let sources = Vec::new();
        Self { sources, cloak }
    }

    /// The citation of the page of `evidence`, with a space before it. Empty
    /// for a page without a web address, which a snapshot edited by hand can
    /// have.
    fn cite(&mut self, evidence: &'a Evidence) -> String {
        if web_address(&evidence.url).is_none() {
            return String::new();
        }
        let url = canonical_url(&evidence.url);
        let known = self
            .sources
            .iter()
            .position(|source| canonical_url(&source.url) == url);
        let at = known.unwrap_or_else(|| {
            self.sources.push(evidence);
            self.sources.len() - 1
        });
        format!(" [#{}]", at + 1)
    }

    fn text(&self, text: &str) -> String {
        page_text(text, self.cloak)
    }

    /// The words of the page and its citation: `"..." [#n]`.
    fn quote(&mut self, evidence: &'a Evidence) -> String {
        let quote = self.text(&evidence.quote);
        format!("\"{quote}\"{}", self.cite(evidence))
    }

    /// `name: value [#n]` for each recorded detail.
    fn details(&mut self, item: &'a TrackItem) -> Vec<String> {
        let details = item.details.iter();
        details
            .map(|(name, value)| {
                let text = format!("{}: {}", self.text(name), self.text(&value.value));
                text + &self.cite(value)
            })
            .collect()
    }

    fn table(&self, site_types: &BTreeMap<String, SiteType>) -> String {
        if self.sources.is_empty() {
            return "No page is cited.\n".to_string();
        }
        references_table(&self.sources, self.cloak, site_types)
    }
}

/// How many items are under each heading of a newsletter.
///
/// It is written as [`counts_line`] says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpdateCounts {
    /// New items.
    pub added: usize,
    /// Items with another value, or back after they ended.
    pub changed: usize,
    /// Items that ended.
    pub removed: usize,
    /// Items not found, with no evidence that they ended.
    pub unconfirmed: usize,
}

impl UpdateCounts {
    /// The items that are news: added, changed or removed. An edition with none
    /// is quiet.
    #[must_use]
    pub fn news(&self) -> usize {
        self.added
            .saturating_add(self.changed)
            .saturating_add(self.removed)
    }

    /// Read a line in exactly the form it is written in.
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.trim().split(", ");
        let mut count = |label: &str| {
            let number = parts.next()?.strip_suffix(label)?.strip_suffix(' ')?;
            number.parse().ok()
        };
        let counts = Self {
            added: count("added")?,
            changed: count("changed")?,
            removed: count("removed")?,
            unconfirmed: count("not confirmed")?,
        };
        parts.next().is_none().then_some(counts)
    }
}

impl From<&Changes> for UpdateCounts {
    fn from(changes: &Changes) -> Self {
        Self {
            added: changes.added.len(),
            changed: changes.changed.len(),
            removed: changes.removed.len(),
            unconfirmed: changes.unconfirmed.len(),
        }
    }
}

impl fmt::Display for UpdateCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} added, {} changed, {} removed, {} not confirmed",
            self.added, self.changed, self.removed, self.unconfirmed
        )
    }
}

/// `"4 added, 2 changed, 1 removed, 3 not confirmed"`: the headline of an
/// edition, also in the newsletter's frontmatter as `counts:`.
#[must_use]
pub fn counts_line(changes: &Changes) -> String {
    UpdateCounts::from(changes).to_string()
}

/// The counts in the frontmatter of the newsletter at `path`, or `None` when it
/// cannot be read or has none.
///
/// Only the start of the file is read. It blocks.
///
/// # Arguments
/// * `path` - an `UPDATE-<edition>.md`, as [`super::newest_update`] gives it.
#[must_use]
pub fn read_update_counts(path: &Path) -> Option<UpdateCounts> {
    /// More than a frontmatter of a newsletter has, in bytes.
    const START: u64 = 4096;
    let file = std::fs::File::open(path).ok()?;
    let mut lines = BufReader::new(file.take(START)).lines();
    if lines.next()?.ok()?.trim_end() != "---" {
        return None;
    }
    lines
        .map_while(Result::ok)
        .take_while(|line| line.trim_end() != "---")
        .find_map(|line| UpdateCounts::parse(line.strip_prefix("counts:")?))
}

/// The newsletter `UPDATE-<edition>.md`, with its frontmatter.
///
/// The period, the counts and every section are written here from `changes`.
/// All four lists have their heading in every edition, with "None." below an
/// empty one.
///
/// # Arguments
/// * `topic` - what is tracked.
/// * `from` - the edition before this one.
/// * `to` - this edition.
/// * `words` - the title, opening and highlights.
/// * `changes` - the differences between the two.
/// * `window` - the `--age` time span, when the run has one.
/// * `extras` - the run's notes and the address style.
#[must_use]
pub fn render_update(
    topic: &str,
    from: &Edition,
    to: &Edition,
    words: &Newsletter,
    changes: &Changes,
    window: Option<&AgeWindow>,
    extras: &Extras<'_>,
) -> String {
    let mut cited = Cited::new(extras.cloak);
    let site_types = extras.site_types.unwrap_or(&NO_TYPES);
    // Below the item in its list.
    let support = |item: &TrackItem| {
        let line = extras.support_of(item, site_types);
        line.map_or_else(String::new, |line| format!("\n  - {line}"))
    };
    let counts = counts_line(changes);
    let mut out = format!("---\nedition: {to}\nprevious: {from}\ncounts: {counts}\n---\n\n");
    let title = cited.text(&words.title);
    put(
        &mut out,
        format_args!("# {title}: {}\n\n", period(from, to)),
    );
    put(&mut out, format_args!("Topic: {}\n\n", cited.text(topic)));
    if let Some(origin) = extras.origin {
        put(&mut out, format_args!("{}\n\n", origin.line()));
    }
    if let Some(window) = window {
        put(&mut out, format_args!("{}\n\n", window.describe()));
    }

    let quiet =
        changes.added.is_empty() && changes.changed.is_empty() && changes.removed.is_empty();
    let compared = extras.origin.filter(|origin| origin.compared);
    let report_day = compared.and_then(|origin| origin.day).map(day_text);
    let summary = if let Some(day) = &report_day {
        let since = if quiet {
            "No changes since then"
        } else {
            "Since then"
        };
        format!("Compared with the report of {day}. {since}: {counts}.")
    } else if quiet {
        format!("No changes since the edition of {from}: {counts}.")
    } else {
        format!("Since the edition of {from}: {counts}.")
    };
    let opening = format!("{summary} {}", cited.text(&words.opening));
    put(&mut out, format_args!("{}\n\n", opening.trim_end()));
    let highlights: Vec<String> = words.highlights.iter().map(|h| cited.text(h)).collect();
    push_list(&mut out, &highlights);

    let since = parse_day(&from.date);
    let added = changes.added.iter();
    let added = added.map(|item| added_line(&mut cited, item, since) + &support(item));
    section(&mut out, "Added", added.collect());
    if changes.left_out > 0 {
        put(
            &mut out,
            format_args!(
                "{} more new {} found and left out, because a run at this depth adds only so \
                 many.\n\n",
                changes.left_out,
                if changes.left_out == 1 {
                    "item was"
                } else {
                    "items were"
                }
            ),
        );
    }
    let changed = changes.changed.iter();
    let changed = changed.map(|change| changed_line(&mut cited, change) + &support(&change.item));
    section(&mut out, "Changed", changed.collect());
    let removed = changes.removed.iter().map(|(item, reason)| {
        let (title, how) = (cited.text(&item.title), cited.text(&reason.value));
        let quote = cited.quote(reason);
        format!("**{title}**: {how}, {quote}{}", support(item))
    });
    section(&mut out, "Removed", removed.collect());
    let unconfirmed = changes.unconfirmed.iter();
    let unconfirmed = unconfirmed.map(|item| unconfirmed_line(&cited, item, to));
    section(&mut out, "Not confirmed this time", unconfirmed.collect());

    match changes.unchanged {
        0 => {}
        1 => out.push_str("1 other item is unchanged.\n\n"),
        n => put(&mut out, format_args!("{n} other items are unchanged.\n\n")),
    }
    let gap = window.and_then(|window| unsearched_days(from, to, window));
    let plainly = compared.map(|_| {
        "An item can be listed as Added because the report's pages did not state it plainly, not \
         because it is new."
            .to_string()
    });
    let summary = compared.filter(|origin| origin.saved_texts).map(|_| {
        "Some of the report's pages were no longer kept in full, so the texts saved with the \
         report were read. A quote from these can be a summary's words, not the page's."
            .to_string()
    });
    let notes = plainly.into_iter().chain(summary).chain(gap);
    let notes = notes.chain(extras.notes.iter().cloned());
    let notes: Vec<String> = notes.map(|note| cited.text(&note)).collect();
    if !notes.is_empty() {
        out.push_str("About this edition:\n\n");
        push_list(&mut out, &notes);
    }
    put(
        &mut out,
        format_args!("## References\n\n{}", cited.table(site_types)),
    );
    out
}

/// The body of `RESEARCH-<date>.md`: every live item with its details, dates and
/// pages, then the ended ones.
///
/// # Arguments
/// * `snapshot` - the items.
/// * `window` - the `--age` time span, when the run has one.
/// * `extras` - the run's notes and the address style.
#[must_use]
pub fn render_current(
    snapshot: &Snapshot,
    window: Option<&AgeWindow>,
    extras: &Extras<'_>,
) -> String {
    current(snapshot, window, extras).0
}

/// The pages that [`render_current`] cites: `[#n]` is at `n - 1`.
pub(super) fn current_sources(snapshot: &Snapshot) -> Vec<&Evidence> {
    current(snapshot, None, &Extras::default()).1
}

fn current<'a>(
    snapshot: &'a Snapshot,
    window: Option<&AgeWindow>,
    extras: &Extras<'_>,
) -> (String, Vec<&'a Evidence>) {
    let mut cited = Cited::new(extras.cloak);
    let (ended, live): (Vec<&TrackItem>, Vec<&TrackItem>) =
        snapshot.items.iter().partition(|item| item.ended);
    let mut out = format!("## Topic\n\n{}\n\n", cited.text(&snapshot.topic));
    if let Some(origin) = extras.origin {
        put(&mut out, format_args!("{}\n\n", origin.line()));
    }
    if let Some(window) = window {
        put(&mut out, format_args!("{}\n\n", window.describe()));
    }
    put(
        &mut out,
        format_args!("Edition {}: {}.\n\n", snapshot.edition, items(live.len())),
    );

    out.push_str("## Items\n\n");
    if live.is_empty() {
        out.push_str("None.\n\n");
    }
    for item in live {
        put(
            &mut out,
            format_args!("### {}\n\n", cited.text(&item.title)),
        );
        if let Some(line) = extras.support_of(item, &snapshot.site_types) {
            put(&mut out, format_args!("{line}\n\n"));
        }
        let mut lines = cited.details(item);
        lines.push(dates_line(item));
        lines.extend(item.evidence.iter().map(|page| page_line(&mut cited, page)));
        push_list(&mut out, &lines);
    }
    if !ended.is_empty() {
        out.push_str("## Ended\n\n");
    }
    for item in ended {
        put(
            &mut out,
            format_args!("### {}\n\n", cited.text(&item.title)),
        );
        if let Some(line) = extras.support_of(item, &snapshot.site_types) {
            put(&mut out, format_args!("{line}\n\n"));
        }
        let mut lines = Vec::new();
        if let Some(ending) = &item.ending {
            let how = cited.text(&ending.evidence.value);
            let quote = cited.quote(&ending.evidence);
            lines.push(format!("Ended: {how}, {quote}"));
            lines.push(format!("Recorded in edition {}", ending.edition));
        }
        lines.extend(cited.details(item));
        lines.push(dates_line(item));
        lines.extend(item.evidence.iter().map(|page| page_line(&mut cited, page)));
        push_list(&mut out, &lines);
    }

    if !extras.notes.is_empty() {
        out.push_str("## Notes\n\n");
        let notes: Vec<String> = extras.notes.iter().map(|note| cited.text(note)).collect();
        push_list(&mut out, &notes);
    }
    put(
        &mut out,
        format_args!(
            "## References Index\n\n{}",
            cited.table(&snapshot.site_types)
        ),
    );
    (out, cited.sources)
}

/// `"1 item"`, `"12 items"`.
pub(super) fn items(count: usize) -> String {
    match count {
        1 => "1 item".to_string(),
        n => format!("{n} items"),
    }
}

/// A heading and its list, or "None.".
fn section(out: &mut String, heading: &str, lines: Vec<String>) {
    put(out, format_args!("## {heading}\n\n"));
    if lines.is_empty() {
        out.push_str("None.\n\n");
    }
    push_list(out, &lines);
}

/// `lines` as a list with a blank line after it; nothing for none.
fn push_list(out: &mut String, lines: &[String]) {
    for line in lines {
        put(out, format_args!("- {line}\n"));
    }
    if !lines.is_empty() {
        out.push('\n');
    }
}

/// A new item, with what a reader must know when it is not news.
fn added_line<'a>(cited: &mut Cited<'a>, item: &'a TrackItem, since: Option<NaiveDate>) -> String {
    let mut remarks = Vec::new();
    let first = first_reported(item).filter(|day| since.is_some_and(|since| *day < since));
    if let Some(first) = first {
        remarks.push(format!("first reported on {}", day_text(first)));
    }
    let ending = item.ending.as_ref().map(|ending| &ending.evidence);
    if let Some(ending) = ending {
        remarks.push(format!(
            "it has already ended: {}",
            cited.text(&ending.value)
        ));
    }
    let mut line = format!("**{}**", cited.text(&item.title));
    if !remarks.is_empty() {
        put(&mut line, format_args!(" ({})", remarks.join("; ")));
    }
    let details = cited.details(item);
    if !details.is_empty() {
        put(&mut line, format_args!(": {}", details.join(", ")));
    }
    if let Some(page) = ending.or(item.evidence.first()) {
        put(&mut line, format_args!(" - {}", cited.quote(page)));
    }
    line
}

/// A changed item, each detail with its value before and after.
fn changed_line<'a>(cited: &mut Cited<'a>, change: &'a Change) -> String {
    let mut parts = Vec::new();
    if change.back {
        // The page that brought it back is the latest of its pages.
        let day = |page: &&Evidence| page.published.as_deref().and_then(parse_day);
        let page = change.item.evidence.iter().max_by_key(day);
        let quote = page.map(|page| format!(", {}", cited.quote(page)));
        parts.push(format!("is back{}", quote.unwrap_or_default()));
    }
    for detail in &change.details {
        let before = cited.text(&detail.before.value) + &cited.cite(&detail.before);
        let after = cited.text(&detail.after.value);
        parts.push(format!(
            "{} from {before} to {after}, {}",
            cited.text(&detail.name),
            cited.quote(&detail.after)
        ));
    }
    format!(
        "**{}**: {}",
        cited.text(&change.item.title),
        parts.join("; ")
    )
}

/// A live item that no page of the run reports.
fn unconfirmed_line(cited: &Cited<'_>, item: &TrackItem, to: &Edition) -> String {
    let looked = match item.misses {
        _ if item.last_checked.as_ref() != Some(to) => "not looked up this time".to_string(),
        0 | 1 => "not confirmed in 1 edition".to_string(),
        n => format!("not confirmed in {n} editions in a row"),
    };
    format!(
        "**{}**: {looked}, last confirmed in edition {}",
        cited.text(&item.title),
        item.last_confirmed
    )
}

/// When the item was first reported and last confirmed.
fn dates_line(item: &TrackItem) -> String {
    let first = first_reported(item).map(|day| format!("First reported on {}; ", day_text(day)));
    format!(
        "{}{} in edition {}, last confirmed in edition {}",
        first.as_deref().unwrap_or_default(),
        if first.is_some() { "added" } else { "Added" },
        item.first_seen,
        item.last_confirmed
    )
}

/// One page that reports the item.
fn page_line<'a>(cited: &mut Cited<'a>, page: &'a Evidence) -> String {
    let day = page.published.as_deref().and_then(parse_day);
    let day = day.map(|day| format!("{}: ", day_text(day)));
    format!("{}{}", day.unwrap_or_default(), cited.quote(page))
}

/// The day of the earliest page known to report the item.
fn first_reported(item: &TrackItem) -> Option<NaiveDate> {
    let ending = item.ending.iter().map(|ending| &ending.evidence);
    let pages = item.evidence.iter().chain(item.details.values());
    pages
        .chain(ending)
        .filter_map(|page| page.published.as_deref().and_then(parse_day))
        .min()
}

/// `"Nothing published from 1 to 14 December was searched."`, when the time span
/// starts after the last edition's day.
fn unsearched_days(from: &Edition, to: &Edition, window: &AgeWindow) -> Option<String> {
    let first = parse_day(&from.date)?;
    let last = parse_day(&window.cutoff_date())?.pred_opt()?;
    let this_year = parse_day(&to.date)?.year();
    if last < first {
        return None;
    }
    let days = if first == last {
        format!("on {}", days_text(first, last, Some(this_year)))
    } else {
        format!("from {}", days_text(first, last, Some(this_year)))
    };
    Some(format!("Nothing published {days} was searched."))
}

/// What an edition covers: `"14 to 22 December 2026"`, and which run of the day
/// it is when that is not the first.
fn period(from: &Edition, to: &Edition) -> String {
    let days = match (parse_day(&from.date), parse_day(&to.date)) {
        (Some(first), Some(last)) => days_text(first, last, None),
        _ => format!("{from} to {to}"),
    };
    match to.run {
        1 => days,
        _ => format!("{days} (edition {to})"),
    }
}

fn day_text(day: NaiveDate) -> String {
    day.format("%-d %B %Y").to_string()
}

/// `first` to `last` without what both share, and without a year when both are
/// in the year `known`.
fn days_text(first: NaiveDate, last: NaiveDate, known: Option<i32>) -> String {
    let same_year = first.year() == last.year();
    let end = if same_year && Some(last.year()) == known {
        last.format("%-d %B").to_string()
    } else {
        day_text(last)
    };
    if first == last {
        return end;
    }
    let start = if same_year && first.month() == last.month() {
        first.format("%-d")
    } else if same_year {
        first.format("%-d %B")
    } else {
        first.format("%-d %B %Y")
    };
    format!("{start} to {end}")
}

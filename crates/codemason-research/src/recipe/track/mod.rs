//! The tracker: what changed in a set of items since the last run.
//!
//! - [`items`] - what is tracked, and which found item is which earlier one.
//! - [`snapshot`] - an edition's items, and `SNAPSHOT-<edition>.json`.
//! - [`diff`] - what was added, changed, removed or not confirmed.
//! - [`run`](mod@run) - joins them into a run. Its `setup` part agrees what to
//!   watch, `search` plans the searches, `extract` reads the pages, `merge`
//!   finds two titles of one item, `recheck` looks earlier items up again and
//!   `write` writes the files.
//! - `baseline` - a finished report as the first edition.
//! - [`words`] - the words at the top of a newsletter.
//! - [`render`] - the newsletter and the current view.
//!
//! The rules of the difference are code, not model calls. A model says which earlier item a
//! page is about and whether the page says it ended; what follows from that is
//! decided here. It cannot take one version for another: titles that each have a
//! number the other lacks are two items.
//!
//! # Which page to believe
//!
//! Each run searches afresh and finds old pages again, so page dates decide,
//! and the order in which pages were found must not. The rules, in order:
//!
//! 1. **Dates that count.** A page has the date in [`Evidence::published`]. One
//!    more than a day after the run's edition cannot be right and counts as
//!    none, in new and in recorded evidence; the one day allows for time
//!    zones. New evidence is recorded without such a date.
//! 2. **Pages with no say.** These are set aside before any other rule:
//!    - For a value: a page dated before the recorded value's page, or before a
//!      later page that confirmed the value. When the value was recorded from a
//!      page without a date, the day of that edition is its floor, and a page
//!      dated on that day or before has no say either. A page that only
//!      confirms a value does not move the floor.
//!    - For a value: a page without a date whose value was recorded and then
//!      replaced by another page. It is known by its URL and that value, and
//!      counts again once it gives another value or has a date. A page that
//!      replaced its own value is not such a page: it is up to date.
//!    - For the end of a live item: a page that says it ended and is dated
//!      before the item's latest page. When it announced the end for a day
//!      after its own date, that day is its date here and in rules 3 to 6.
//!      Before that day it is no end: it reports the item as live, unless
//!      another page says that it ended or it had ended already.
//!    - For the end of any item: a page without a date that says it ended and
//!      was overruled before, by rule 5 or 6. It is known by its URL, and counts
//!      again once it has a date.
//! 3. **Rank.** Of the others the latest is believed, for a value as for
//!    whether the item ended. A page with a date is before one without.
//! 4. **Ties.** Of pages with the same date, or all without one, a page that
//!    gives the recorded value or state is believed, so what is recorded
//!    stays. When there is none, the first found is.
//! 5. **An end without a date.** Rule 3 does not let a dated page outweigh an
//!    undated one that says the item ended, unless the dated one reports it as
//!    live and is from after the previous edition's day. When the undated page
//!    gives the day of the end, the dated one must be from after that day too.
//!    The undated page is then overruled. Undated pages that disagree about it
//!    are a tie by rule 4, which overrules neither.
//! 6. **Back.** An ended item is live again only when the page believed is
//!    dated after the page that ended it, or after the day of the edition that
//!    recorded the end when that page has no date. Every page without a date
//!    that said it ended is then overruled.
//!
//! A page with no say in a value can still report the item as live. One with no
//! say in the end is not used at all.
//!
//! Depends on [`crate::recipe::evidence`] for the quote-checked values and
//! how they are compared.

use chrono::NaiveDate;

use crate::recipe::evidence::Evidence;

mod baseline;
pub mod diff;
mod extract;
pub mod items;
mod merge;
mod recheck;
pub mod render;
pub mod run;
mod search;
mod setup;
pub mod snapshot;
pub mod words;
mod write;

pub(crate) use baseline::ReportOnDisk;
pub use baseline::is_report_file;
pub use diff::{
    Change, Changes, DetailChange, Recheck, compare, items_to_recheck, take_back_changes,
};
pub use items::{Ending, Found, Matched, ReplacedValue, TrackItem, match_items};
pub(crate) use render::without_origin_link;
pub use render::{
    Extras, Origin, UpdateCounts, counts_line, read_update_counts, render_current, render_update,
};
pub use run::{ITEMS_FOUND, RECHECKED, TRACK_STAGES, track_stages};
pub use setup::MAX_DETAILS;
pub(crate) use setup::usable;
pub use snapshot::{
    Edition, InvalidEdition, SNAPSHOT_VERSION, Snapshot, StartedFrom, item_support,
    newest_snapshot, newest_update, next_edition, save_snapshot, saved_editions, saved_update,
    snapshot_path, update_path,
};
pub use words::Newsletter;

/// The day `text` states, or `None` when it is not a date.
fn parse_day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// Reads page dates as the run of one edition does.
#[derive(Debug, Clone, Copy)]
struct Dates {
    /// The last day a page can have been published on.
    last: Option<NaiveDate>,
}

impl Dates {
    /// The dates that count in the run of `edition`.
    fn of_run(edition: &Edition) -> Self {
        // One day more, for time zones ahead of the edition's.
        let last = parse_day(&edition.date).and_then(|day| day.succ_opt());
        Self { last }
    }

    /// The day `text` states, unless it is not a date or cannot be right.
    fn day(self, text: &str) -> Option<NaiveDate> {
        parse_day(text).filter(|day| self.last.is_none_or(|last| *day <= last))
    }

    /// The day the page of `evidence` was published, when it says so.
    fn page(self, evidence: &Evidence) -> Option<NaiveDate> {
        evidence.published.as_deref().and_then(|day| self.day(day))
    }

    /// The day from which `page` counts for whether its item ended: the day it
    /// was published, or the later day of the end that it announced by then.
    /// A page without a date has none, whatever end it announced.
    fn state(self, page: &Found) -> Option<NaiveDate> {
        let published = self.page(&page.evidence)?;
        let end = page.end_day.filter(|_| page.ended);
        Some(end.map_or(published, |end| end.max(published)))
    }

    /// The highest of `pages` by rank: the latest, and any dated one before one
    /// without a date. Of equals the first that `keeps` what is recorded, or
    /// else the first.
    ///
    /// # Arguments
    /// * `pages` - in the order they were found.
    /// * `day` - the day of each.
    /// * `keeps` - whether a page gives what is recorded.
    fn highest<'a, T>(
        self,
        pages: impl IntoIterator<Item = &'a T>,
        day: impl Fn(&T) -> Option<NaiveDate>,
        keeps: impl Fn(&T) -> bool,
    ) -> Option<&'a T> {
        // `None` is less than any day.
        let rank = |page: &T| (day(page), keeps(page));
        pages.into_iter().reduce(
            |best, page| {
                if rank(page) > rank(best) { page } else { best }
            },
        )
    }
}

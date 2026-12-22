//! The tracker: what changed in a set of items since the last run.
//!
//! - [`items`] - what is tracked, and which found item is which earlier one.
//! - [`snapshot`] - an edition's items, and `SNAPSHOT-<edition>.json`.
//! - [`diff`] - what was added, changed, removed or not confirmed.
//!
//! The rules here are code, not model calls. A model says which earlier item a
//! page is about and whether the page says it ended; what follows from that is
//! decided here.
//!
//! **Page dates decide.** Each run searches afresh and finds old pages again,
//! so of two pages that disagree the later one is believed. A page with a date
//! is believed before one without, and of two that are equal the first found
//! is. A page has a date when [`Evidence::published`] holds a valid one.
//!
//! Depends on [`crate::recipe::evidence`] for the quote-checked values and
//! how they are compared.

use chrono::NaiveDate;

use crate::recipe::evidence::Evidence;

pub mod diff;
pub mod items;
pub mod snapshot;

pub use diff::{
    Change, Changes, DetailChange, Recheck, compare, items_to_recheck, take_back_changes,
};
pub use items::{Ending, Found, Matched, TrackItem, match_items};
pub use snapshot::{
    Edition, InvalidEdition, SNAPSHOT_VERSION, Snapshot, newest_snapshot, next_edition,
    save_snapshot, snapshot_path,
};

/// The day `text` states, or `None` when it is not a date.
fn parse_day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// The day the page of `evidence` was published, when it says so.
fn page_day(evidence: &Evidence) -> Option<NaiveDate> {
    evidence.published.as_deref().and_then(parse_day)
}

/// The one of `pages` to believe: the latest, a dated one before an undated
/// one, and the first of equals.
///
/// # Arguments
/// * `pages` - in the order they were found.
/// * `evidence` - the evidence that dates each.
fn latest<'a, T>(
    pages: impl IntoIterator<Item = &'a T>,
    evidence: impl Fn(&T) -> &Evidence,
) -> Option<&'a T> {
    pages.into_iter().reduce(|best, page| {
        // `None` is less than any day.
        if page_day(evidence(page)) > page_day(evidence(best)) {
            page
        } else {
            best
        }
    })
}

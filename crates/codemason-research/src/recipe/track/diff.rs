//! What is different between two editions of a tracker.
//!
//! Not finding an item is never a reason to call it removed: only a page that
//! says it ended is.
//!
//! Depends on [`super::items`] and [`super::snapshot`] for what is compared.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;

use super::items::{Ending, Found, Matched, TrackItem, add_pages, new_id};
use super::snapshot::{Edition, SNAPSHOT_VERSION, Snapshot};
use super::{latest, page_day, parse_day};
use crate::recipe::evidence::{Evidence, same_value};

/// What looking an item up again gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recheck {
    /// A page reports it.
    Confirmed(Found),
    /// A page says it ended.
    Ended(Evidence),
    /// It was looked for, and no page says either.
    NotConfirmed,
}

/// The differences between two editions.
///
/// Each item of the earlier snapshot is in one of `changed`, `removed` and
/// `unconfirmed`, or counted in `unchanged`, or had ended before and still is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Items that match no earlier one, in the order they were first found.
    /// One that had already ended has [`TrackItem::ended`] set.
    pub added: Vec<TrackItem>,
    /// Items with a detail that has another value, and items that are back.
    pub changed: Vec<Change>,
    /// Items that ended, each with what says so.
    pub removed: Vec<(TrackItem, Evidence)>,
    /// Live items with no evidence either way.
    pub unconfirmed: Vec<TrackItem>,
    /// How many live items were confirmed with nothing changed.
    pub unchanged: usize,
    /// How many new items, not pages, were over the limit and left out.
    pub left_out: usize,
}

/// An item that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The item as it is now.
    pub item: TrackItem,
    /// The details that have another value, by name. May be empty when the
    /// item is `back`.
    pub details: Vec<DetailChange>,
    /// It had ended and is live again.
    pub back: bool,
}

/// A detail that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailChange {
    /// The detail's name.
    pub name: String,
    /// The recorded value.
    pub before: Evidence,
    /// The new value.
    pub after: Evidence,
}

/// The snapshot of `edition`, and how it differs from `previous`.
///
/// For the first run of a tracker, `previous` is a snapshot without items.
///
/// Page dates decide, as the [module above](super) says:
///
/// - **Details.** A page dated before the recorded value's page, or before a
///   later page that confirmed that value, has no say in it. Of the other
///   pages the one to believe gives the value. The same value in other words
///   keeps the recorded one. A detail recorded for the first time is not a
///   change, and one that no page gives is kept.
/// - **Ended.** A page that says a live item ended has no say when it is dated
///   before the item's latest page. An item for which only such pages were
///   found is treated as not found. Of the other pages the one to believe
///   decides.
/// - **Back.** An ended item is live again when the page to believe reports it
///   as live and is dated after the page that ended it, or after the edition
///   that recorded the end when that page has no date.
/// - When an item ended, its details stay as last recorded. When it did not,
///   the details from a page that says it did are not used.
///
/// An item that `matched` and `rechecks` both lack is unconfirmed, with
/// [`misses`](TrackItem::misses) and [`last_checked`](TrackItem::last_checked)
/// as they were. A re-check of an id that `previous` lacks is ignored; such an
/// id in `matched` makes its pages new.
///
/// New items follow the earlier ones in the snapshot, in the order they were
/// first found, and the limit leaves out the last of them. An earlier item is
/// never left out.
///
/// # Arguments
/// * `previous` - the last snapshot.
/// * `matched` - what this run found, from [`match_items`](super::match_items).
/// * `rechecks` - what looking items up again gave, by id.
/// * `max_new` - the most items to add.
/// * `edition` - the edition of this run.
#[must_use]
pub fn compare(
    previous: &Snapshot,
    matched: Matched,
    mut rechecks: BTreeMap<String, Recheck>,
    max_new: usize,
    edition: Edition,
) -> (Snapshot, Changes) {
    let Matched { known, mut new } = matched;
    let mut reports: BTreeMap<String, Vec<Found>> = BTreeMap::new();
    for (id, pages) in known {
        if previous.items.iter().any(|item| item.id == id) {
            reports.entry(id).or_default().extend(pages);
        } else {
            new.extend(pages);
        }
    }

    let mut changes = Changes::default();
    let mut items = Vec::with_capacity(previous.items.len());
    for earlier in &previous.items {
        let pages = reports.remove(&earlier.id).unwrap_or_default();
        let recheck = rechecks.remove(&earlier.id);
        let item = settle(earlier.clone(), pages, recheck, &edition, &mut changes);
        items.push(item);
    }

    let new = by_title(new);
    changes.left_out = new.len().saturating_sub(max_new);
    let mut taken: BTreeSet<String> = items.iter().map(|item| item.id.clone()).collect();
    for (title, pages) in new.into_iter().take(max_new) {
        let id = new_id(&title, &taken);
        taken.insert(id.clone());
        changes.added.push(new_item(id, title, &pages, &edition));
    }
    items.extend(changes.added.iter().cloned());

    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        edition,
        topic: previous.topic.clone(),
        items,
    };
    (snapshot, changes)
}

/// The earlier `item` as of `edition`, with what happened to it put in
/// `changes`.
///
/// `pages` report it in this run, and `recheck` is what looking it up gave.
fn settle(
    mut item: TrackItem,
    mut pages: Vec<Found>,
    recheck: Option<Recheck>,
    edition: &Edition,
    changes: &mut Changes,
) -> TrackItem {
    let looked_up = recheck.is_some();
    match recheck {
        Some(Recheck::Confirmed(page)) => pages.push(page),
        Some(Recheck::Ended(evidence)) => pages.push(Found {
            title: item.title.clone(),
            matches: None,
            details: BTreeMap::new(),
            ended: true,
            evidence,
        }),
        Some(Recheck::NotConfirmed) | None => {}
    }
    pages.retain(|page| counts(&item, page));
    if looked_up || !pages.is_empty() {
        item.last_checked = Some(edition.clone());
    }

    let Some(believed) = latest(&pages, |page| &page.evidence) else {
        if !item.ended {
            if looked_up {
                item.misses = item.misses.saturating_add(1);
            }
            changes.unconfirmed.push(item.clone());
        }
        return item;
    };
    let is_later = page_day(&believed.evidence) > end_day(&item);
    match (item.ended, believed.ended) {
        (false, true) => {
            let evidence = believed.evidence.clone();
            item.ended = true;
            item.ending = Some(Ending {
                evidence: evidence.clone(),
                edition: edition.clone(),
            });
            changes.removed.push((item.clone(), evidence));
        }
        (true, true) => {
            // Older pages that still report it as live must not bring it back.
            if let Some(ending) = &mut item.ending
                && is_later
            {
                ending.evidence = believed.evidence.clone();
            }
        }
        (true, false) if !is_later => {}
        (back, false) => {
            item.ended = false;
            item.ending = None;
            item.misses = 0;
            item.last_confirmed = edition.clone();
            pages.retain(|page| !page.ended);
            add_pages(&mut item.evidence, pages.iter().map(|page| &page.evidence));
            let details = update_details(&mut item, &pages);
            if back || !details.is_empty() {
                changes.changed.push(Change {
                    item: item.clone(),
                    details,
                    back,
                });
            } else {
                changes.unchanged += 1;
            }
        }
    }
    item
}

/// Whether `page` has a say in what became of `item`: not when it says that
/// the live item ended and is older than the latest page about it.
fn counts(item: &TrackItem, page: &Found) -> bool {
    if item.ended || !page.ended {
        return true;
    }
    let known = item.evidence.iter().chain(item.details.values());
    let known = known.filter_map(page_day).max();
    page_day(&page.evidence).is_none_or(|day| Some(day) >= known)
}

/// The day after which a page can report an ended item as live again.
fn end_day(item: &TrackItem) -> Option<NaiveDate> {
    match &item.ending {
        Some(end) => page_day(&end.evidence).or_else(|| parse_day(&end.edition.date)),
        None => parse_day(&item.last_confirmed.date),
    }
}

/// Bring the details of `item` up to date with `pages`, and return the changes
/// by name.
fn update_details(item: &mut TrackItem, pages: &[Found]) -> Vec<DetailChange> {
    let names: BTreeSet<&String> = pages.iter().flat_map(|page| page.details.keys()).collect();
    let mut changes = Vec::new();
    for name in names {
        let recorded = item.details.get(name);
        let confirmed = item.detail_dates.get(name).and_then(|day| parse_day(day));
        let known = recorded.and_then(page_day).max(confirmed);
        let given = pages.iter().filter_map(|page| page.details.get(name));
        let given = given.filter(|value| page_day(value).is_none_or(|day| Some(day) >= known));
        let Some(value) = latest(given, |value| value) else {
            continue;
        };
        match recorded {
            // Some values have nothing to compare, such as "?".
            Some(before)
                if same_value(&before.value, &value.value) || before.value == value.value =>
            {
                note_date(item, name, value);
            }
            before => {
                changes.extend(before.map(|before| DetailChange {
                    name: name.clone(),
                    before: before.clone(),
                    after: value.clone(),
                }));
                item.details.insert(name.clone(), value.clone());
                item.detail_dates.remove(name);
            }
        }
    }
    changes
}

/// Note in [`TrackItem::detail_dates`] that `page` gives the recorded value of
/// the detail `name`, when it is later than the pages known to.
fn note_date(item: &mut TrackItem, name: &str, page: &Evidence) {
    let noted = item.detail_dates.get(name).and_then(|day| parse_day(day));
    let known = item.details.get(name).and_then(page_day).max(noted);
    if let Some(day) = page_day(page)
        && Some(day) > known
    {
        item.detail_dates.insert(name.to_string(), day.to_string());
    }
}

/// The pages of each new title, under the first page's wording of it.
fn by_title(new: Vec<Found>) -> Vec<(String, Vec<Found>)> {
    let mut titles: Vec<(String, Vec<Found>)> = Vec::new();
    for page in new {
        match titles
            .iter_mut()
            .find(|(title, _)| same_value(title, &page.title))
        {
            Some((_, pages)) => pages.push(page),
            None => titles.push((page.title.clone(), vec![page])),
        }
    }
    titles
}

/// The item that `pages` report for the first time.
fn new_item(id: String, title: String, pages: &[Found], edition: &Edition) -> TrackItem {
    let end = latest(pages, |page| &page.evidence).filter(|page| page.ended);
    let mut item = TrackItem {
        id,
        title,
        details: BTreeMap::new(),
        detail_dates: BTreeMap::new(),
        ended: end.is_some(),
        ending: end.map(|page| Ending {
            evidence: page.evidence.clone(),
            edition: edition.clone(),
        }),
        evidence: Vec::new(),
        first_seen: edition.clone(),
        last_confirmed: edition.clone(),
        last_checked: Some(edition.clone()),
        misses: 0,
    };
    let live: Vec<Found> = pages.iter().filter(|page| !page.ended).cloned().collect();
    add_pages(&mut item.evidence, live.iter().map(|page| &page.evidence));
    // There is no recorded value for what a page about the end says to replace.
    let giving = if item.ended { pages } else { &live };
    update_details(&mut item, giving);
    item
}

/// The items to look up again, most urgent first: live ones that no page in
/// `matched` reports. A page that says an item ended but is too old to count,
/// as [`compare`] says, does not report it.
///
/// Those longest without confirmation come first, then those least recently
/// checked, then the snapshot's order. Whatever the caller has no time for, it
/// leaves out of `rechecks`, and it comes earlier next time.
///
/// # Arguments
/// * `previous` - the last snapshot.
/// * `matched` - what this run found.
#[must_use]
pub fn items_to_recheck<'a>(previous: &'a Snapshot, matched: &Matched) -> Vec<&'a TrackItem> {
    let reported = |item: &TrackItem| {
        let mut known = matched.known.iter().filter(|(id, _)| *id == item.id);
        known.any(|(_, pages)| pages.iter().any(|page| counts(item, page)))
    };
    let mut items: Vec<&TrackItem> = previous
        .items
        .iter()
        .filter(|item| !item.ended && !reported(item))
        .collect();
    // An edition it was never checked in, `None`, is before any other.
    items.sort_by_key(|item| (&item.last_confirmed, &item.last_checked));
    items
}

/// Take back changes whose two values mean the same.
///
/// The earlier value and its evidence return in `snapshot` and in `changes`.
/// An item with no change left is unchanged, unless it is back. Nothing else
/// can be altered: a pair that is not a change in `changes` does nothing.
///
/// # Arguments
/// * `snapshot` - the new snapshot, from [`compare`].
/// * `changes` - the differences that came with it.
/// * `same` - the item id and detail name of each change to take back.
pub fn take_back_changes(
    snapshot: &mut Snapshot,
    changes: &mut Changes,
    same: &BTreeSet<(String, String)>,
) {
    changes.changed.retain_mut(|change| {
        let id = change.item.id.clone();
        change.details.retain(|detail| {
            let taken_back = same.contains(&(id.clone(), detail.name.clone()));
            if taken_back {
                let recorded = snapshot.items.iter_mut().find(|item| item.id == id);
                for item in recorded.into_iter().chain([&mut change.item]) {
                    item.details
                        .insert(detail.name.clone(), detail.before.clone());
                    note_date(item, &detail.name, &detail.after);
                }
            }
            !taken_back
        });
        let still_changed = change.back || !change.details.is_empty();
        if !still_changed {
            changes.unchanged += 1;
        }
        still_changed
    });
}

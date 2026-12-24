//! What is different between two editions of a tracker.
//!
//! Not finding an item is never a reason to call it removed: only a page that
//! says it ended is.
//!
//! Depends on [`super::items`] and [`super::snapshot`] for what is compared.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;

use super::items::{Ending, Found, Matched, ReplacedValue, TrackItem, add_pages, new_id, remember};
use super::snapshot::{Edition, SNAPSHOT_VERSION, Snapshot};
use super::{Dates, parse_day};
use crate::recipe::evidence::{Evidence, same_value};

/// What looking an item up again gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recheck {
    /// A page reports it.
    Confirmed(Found),
    /// A page says it ended.
    Ended(Found),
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
/// The [module above](super) says which page is believed. What follows from it:
///
/// - The same value in other words keeps the recorded one. A detail recorded
///   for the first time is not a change, and one that no page gives is kept.
/// - An item for which only pages without a say were found is treated as not
///   found.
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
    let dates = Dates::of_run(&edition);
    let Matched { known, mut new } = matched;
    let mut reports: BTreeMap<String, Vec<Found>> = BTreeMap::new();
    for (id, pages) in known {
        if previous.items.iter().any(|item| item.id == id) {
            reports.entry(id).or_default().extend(pages);
        } else {
            new.extend(pages);
        }
    }

    let run = Run {
        since: parse_day(&previous.edition.date),
        edition: &edition,
        dates,
    };
    let mut changes = Changes::default();
    let mut items = Vec::with_capacity(previous.items.len());
    for earlier in &previous.items {
        let pages = reports.remove(&earlier.id).unwrap_or_default();
        let recheck = rechecks.remove(&earlier.id);
        let looked_up = recheck.is_some();
        let pages = reports_of(earlier, pages, recheck, dates);
        let item = settle(&run, earlier.clone(), pages, looked_up, &mut changes);
        items.push(item);
    }

    let new = by_title(new);
    changes.left_out = new.len().saturating_sub(max_new);
    let mut taken: BTreeSet<String> = items.iter().map(|item| item.id.clone()).collect();
    for (title, pages) in new.into_iter().take(max_new) {
        let id = new_id(&title, &taken);
        taken.insert(id.clone());
        changes.added.push(new_item(&run, id, title, pages));
    }
    items.extend(changes.added.iter().cloned());

    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        edition,
        topic: previous.topic.clone(),
        started_from: previous.started_from.clone(),
        items,
        site_types: previous.site_types.clone(),
        copies: previous.copies.clone(),
    };
    (snapshot, changes)
}

/// What the rules need to know about a run.
struct Run<'a> {
    /// The day of the edition before it.
    since: Option<NaiveDate>,
    edition: &'a Edition,
    dates: Dates,
}

impl Run<'_> {
    /// The one of `pages` to believe about whether the item ended.
    ///
    /// One that announces an end is not asked when the item has ended or another
    /// page says so. `recorded_ended` is the item's recorded state, `None` for a
    /// new item.
    fn believed<'a>(&self, pages: &'a [Found], recorded_ended: Option<bool>) -> Option<&'a Found> {
        let day = |page: &Found| self.dates.state(page);
        let highest = |pages: Vec<&'a Found>| {
            let keeps = |page: &Found| Some(page.ended) == recorded_ended;
            self.dates.highest(pages, day, keeps)
        };
        let over = recorded_ended == Some(true) || pages.iter().any(|page| page.ended);
        let asked = pages.iter().filter(|page| !(over && page.announces_end()));
        let best = highest(asked.clone().collect())?;
        let undated = asked.filter(|page| day(page).is_none()).collect();
        match highest(undated) {
            Some(end) if !best.ended && end.ended && !self.has_news(pages) => Some(end),
            _ => Some(best),
        }
    }

    /// Whether a page reports the item as live and is from after the last
    /// edition's day, which is what an end without a date yields to. It must also
    /// be from after the day of that end, when the page gives one. An announced
    /// end is no such report.
    fn has_news(&self, pages: &[Found]) -> bool {
        let day = |page: &Found| self.dates.page(&page.evidence);
        let undated = pages
            .iter()
            .filter(|page| page.ended && day(page).is_none());
        let since = undated
            .filter_map(|page| page.end_day)
            .max()
            .max(self.since);
        pages
            .iter()
            .any(|page| !page.ended && !page.announces_end() && day(page) > since)
    }

    /// The URLs of the pages without a date that say the item ended.
    fn undated_ends(&self, pages: &[Found]) -> Vec<String> {
        pages
            .iter()
            .filter(|page| page.ended && self.dates.page(&page.evidence).is_none())
            .map(|page| page.evidence.url.clone())
            .collect()
    }
}

/// The pages that have a say in what became of `item`: `pages`, and the one
/// from looking it up again.
fn reports_of(
    item: &TrackItem,
    mut pages: Vec<Found>,
    recheck: Option<Recheck>,
    dates: Dates,
) -> Vec<Found> {
    match recheck {
        Some(Recheck::Confirmed(page) | Recheck::Ended(page)) => pages.push(page),
        Some(Recheck::NotConfirmed) | None => {}
    }
    pages.retain(|page| counts(item, page, dates));
    drop_wrong_dates(&mut pages, dates);
    pages
}

/// Take the dates that do not count off `pages`. Recorded, they would come to
/// count in a later run.
fn drop_wrong_dates(pages: &mut [Found], dates: Dates) {
    for page in pages {
        for evidence in page.details.values_mut().chain([&mut page.evidence]) {
            if dates.page(evidence).is_none() {
                evidence.published = None;
            }
        }
    }
}

/// The earlier `item` as of `run`, with what happened to it put in `changes`.
///
/// `pages` are those with a say, and `looked_up` is whether it was looked up
/// again.
fn settle(
    run: &Run<'_>,
    mut item: TrackItem,
    mut pages: Vec<Found>,
    looked_up: bool,
    changes: &mut Changes,
) -> TrackItem {
    let Run { edition, dates, .. } = *run;
    if looked_up || !pages.is_empty() {
        item.last_checked = Some(edition.clone());
    }

    let Some(believed) = run.believed(&pages, Some(item.ended)) else {
        if !item.ended {
            if looked_up {
                item.misses = item.misses.saturating_add(1);
            }
            changes.unconfirmed.push(item.clone());
        }
        return item;
    };
    let undated_ends = run.undated_ends(&pages);
    let is_later = dates.state(believed) > end_day(&item, dates);
    match (item.ended, believed.ended) {
        (false, true) => {
            let evidence = believed.evidence.clone();
            item.ended = true;
            item.ending = Some(Ending {
                evidence: evidence.clone(),
                day: believed.end_day.map(|day| day.to_string()),
                edition: edition.clone(),
                undated: Vec::new(),
            });
            note_undated_ends(&mut item, undated_ends);
            changes.removed.push((item.clone(), evidence));
        }
        (true, true) => {
            // Older pages that still report it as live must not bring it back.
            if let Some(ending) = &mut item.ending
                && is_later
            {
                ending.evidence = believed.evidence.clone();
                ending.day = believed.end_day.map(|day| day.to_string());
            }
            note_undated_ends(&mut item, undated_ends);
        }
        (true, false) if !is_later => note_undated_ends(&mut item, undated_ends),
        (back, false) => {
            item.ended = false;
            if let Some(ending) = item.ending.take() {
                let undated = dates.page(&ending.evidence).is_none();
                let last = undated.then_some(ending.evidence.url);
                let urls = ending.undated.into_iter().chain(last);
                remember(&mut item.overruled_endings, urls);
            }
            if run.has_news(&pages) {
                remember(&mut item.overruled_endings, undated_ends);
            }
            item.misses = 0;
            item.last_confirmed = edition.clone();
            pages.retain(|page| !page.ended);
            add_pages(
                &mut item.evidence,
                pages.iter().map(|page| &page.evidence),
                dates,
            );
            let details = update_details(run, &mut item, &pages);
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

/// Add `urls` to those that said the ended `item` ended.
fn note_undated_ends(item: &mut TrackItem, urls: Vec<String>) {
    if let Some(ending) = &mut item.ending {
        remember(&mut ending.undated, urls);
    }
}

/// Whether `page` has a say in what became of `item`: not when it says that
/// the item ended and was overruled before, or that a live item ended and is
/// older than the latest page about it.
fn counts(item: &TrackItem, page: &Found, dates: Dates) -> bool {
    if !page.ended {
        return true;
    }
    let day = dates.state(page);
    if day.is_none() && item.overruled_endings.contains(&page.evidence.url) {
        return false;
    }
    if item.ended {
        return true;
    }
    let known = item.evidence.iter().chain(item.details.values());
    let known = known.filter_map(|page| dates.page(page)).max();
    day.is_none() || day >= known
}

/// The day after which a page can report an ended item as live again.
fn end_day(item: &TrackItem, dates: Dates) -> Option<NaiveDate> {
    match &item.ending {
        Some(end) => dates
            .page(&end.evidence)
            .map(|published| {
                let day = end.day.as_deref().and_then(parse_day);
                day.map_or(published, |day| day.max(published))
            })
            .or_else(|| parse_day(&end.edition.date)),
        None => parse_day(&item.last_confirmed.date),
    }
}

/// Bring the details of `item` up to date with `pages`, and return the changes
/// by name.
fn update_details(run: &Run<'_>, item: &mut TrackItem, pages: &[Found]) -> Vec<DetailChange> {
    let Run { edition, dates, .. } = *run;
    let names: BTreeSet<&String> = pages.iter().flat_map(|page| page.details.keys()).collect();
    let mut changes = Vec::new();
    for name in names {
        let all_given = pages.iter().filter_map(|page| page.details.get(name));
        forget_replaced(item, name, all_given.clone(), dates);
        let recorded = item.details.get(name);
        let is_recorded =
            |value: &Evidence| recorded.is_some_and(|r| is_same(&r.value, &value.value));
        let known = confirmed_day(item, name, dates);
        let floor = item.detail_floors.get(name);
        let floor = floor.and_then(|day| dates.day(day));
        let has_say = |day: NaiveDate| Some(day) >= known && Some(day) > floor;
        let given = all_given.clone();
        let given = given.filter(|value| dates.page(value).is_none_or(has_say));
        let replaced = item.replaced_values.get(name);
        let is_replaced = |url: &str| replaced.is_some_and(|r| r.iter().any(|old| old.url == url));
        let given = given.filter(|value| !is_replaced(&value.url));
        let Some(value) = dates.highest(given, |value| dates.page(value), is_recorded) else {
            continue;
        };
        if is_recorded(value) {
            note_date(item, name, value, dates);
            continue;
        }
        if let Some(before) = recorded {
            changes.push(DetailChange {
                name: name.clone(),
                before: before.clone(),
                after: value.clone(),
            });
            let before_is_dated = dates.page(before).is_some();
            let before = ReplacedValue {
                url: before.url.clone(),
                value: before.value.clone(),
            };
            // Not when that page changed itself: it is up to date. Adding it to
            // take it out again could push another page off a full list.
            if !before_is_dated && only_repeats(&before, all_given, dates) {
                let replaced = item.replaced_values.entry(name.clone()).or_default();
                remember(replaced, [before]);
            }
        }
        item.details.insert(name.clone(), value.clone());
        item.detail_dates.remove(name);
        // Without a date the value would yield to the very page it replaced.
        if dates.page(value).is_none() {
            item.detail_floors
                .insert(name.clone(), edition.date.clone());
        } else {
            item.detail_floors.remove(name);
        }
    }
    changes
}

/// Whether two values are the same, also those with nothing to compare, such
/// as "?".
fn is_same(a: &str, b: &str) -> bool {
    same_value(a, b) || a == b
}

/// Forget that a page was replaced for the detail `name` when it is among
/// `given` with another value or a date: it counts again. So a page that is
/// still remembered after this has no say.
fn forget_replaced<'a>(
    item: &mut TrackItem,
    name: &str,
    given: impl Iterator<Item = &'a Evidence> + Clone,
    dates: Dates,
) {
    let Some(replaced) = item.replaced_values.get_mut(name) else {
        return;
    };
    replaced.retain(|old| only_repeats(old, given.clone(), dates));
    if replaced.is_empty() {
        item.replaced_values.remove(name);
    }
}

/// Whether the page of `old` gives nothing else in `given`: no other value and
/// no date. Also when it is not among `given`.
fn only_repeats<'a>(
    old: &ReplacedValue,
    given: impl Iterator<Item = &'a Evidence>,
    dates: Dates,
) -> bool {
    let mut now = given.filter(|value| value.url == old.url);
    now.all(|value| dates.page(value).is_none() && is_same(&value.value, &old.value))
}

/// The day of the latest page known to give the recorded value of the detail
/// `name`.
fn confirmed_day(item: &TrackItem, name: &str, dates: Dates) -> Option<NaiveDate> {
    let recorded = item.details.get(name).and_then(|page| dates.page(page));
    let again = item.detail_dates.get(name).and_then(|day| dates.day(day));
    recorded.max(again)
}

/// Note in [`TrackItem::detail_dates`] that `page` gives the recorded value of
/// the detail `name`, when it is later than the pages known to.
fn note_date(item: &mut TrackItem, name: &str, page: &Evidence, dates: Dates) {
    if let Some(day) = dates.page(page)
        && Some(day) > confirmed_day(item, name, dates)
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
fn new_item(run: &Run<'_>, id: String, title: String, mut pages: Vec<Found>) -> TrackItem {
    let Run { edition, dates, .. } = *run;
    drop_wrong_dates(&mut pages, dates);
    let end = run.believed(&pages, None).filter(|page| page.ended);
    let mut item = TrackItem {
        id,
        title,
        details: BTreeMap::new(),
        detail_dates: BTreeMap::new(),
        detail_floors: BTreeMap::new(),
        replaced_values: BTreeMap::new(),
        overruled_endings: Vec::new(),
        ended: end.is_some(),
        ending: end.map(|page| Ending {
            evidence: page.evidence.clone(),
            day: page.end_day.map(|day| day.to_string()),
            edition: edition.clone(),
            undated: Vec::new(),
        }),
        evidence: Vec::new(),
        first_seen: edition.clone(),
        last_confirmed: edition.clone(),
        last_checked: Some(edition.clone()),
        misses: 0,
    };
    let undated_ends = run.undated_ends(&pages);
    if item.ended {
        note_undated_ends(&mut item, undated_ends);
    } else if run.has_news(&pages) {
        remember(&mut item.overruled_endings, undated_ends);
    }
    let live: Vec<Found> = pages.iter().filter(|page| !page.ended).cloned().collect();
    add_pages(
        &mut item.evidence,
        live.iter().map(|page| &page.evidence),
        dates,
    );
    // There is no recorded value for what a page about the end says to replace.
    let giving = if item.ended { &pages } else { &live };
    update_details(run, &mut item, giving);
    item
}

/// The items to look up again, most urgent first: live ones that no page in
/// `matched` reports. A page without a say, as the [module above](super)
/// tells, does not report it.
///
/// Those least recently checked come first, then those longest without
/// confirmation, then the snapshot's order. So with a limit on how many are
/// looked up, each gets its turn. Whatever the caller has no time for, it
/// leaves out of `rechecks`, and that comes first next time.
///
/// # Arguments
/// * `previous` - the last snapshot.
/// * `matched` - what this run found.
/// * `edition` - the edition of this run.
#[must_use]
pub fn items_to_recheck<'a>(
    previous: &'a Snapshot,
    matched: &Matched,
    edition: &Edition,
) -> Vec<&'a TrackItem> {
    let dates = Dates::of_run(edition);
    let reported = |item: &TrackItem| {
        let mut known = matched.known.iter().filter(|(id, _)| *id == item.id);
        known.any(|(_, pages)| pages.iter().any(|page| counts(item, page, dates)))
    };
    let mut items: Vec<&TrackItem> = previous
        .items
        .iter()
        .filter(|item| !item.ended && !reported(item))
        .collect();
    // An edition it was never checked in, `None`, is before any other.
    items.sort_by_key(|item| (&item.last_checked, &item.last_confirmed));
    items
}

/// Take back changes whose two values can both be true.
///
/// The earlier value returns in `snapshot` and in `changes`, with its evidence,
/// its dates and the pages known to be replaced. The page of the change taken
/// back counts as one that confirmed it, when it has a date.
/// An item with no change left is unchanged, unless it is back. Nothing else
/// can be altered: a pair that is not a change in `changes` does nothing.
///
/// # Arguments
/// * `previous` - the snapshot that [`compare`] was given.
/// * `snapshot` - the new snapshot, from [`compare`].
/// * `changes` - the differences that came with it.
/// * `same` - the item id and detail name of each change to take back.
pub fn take_back_changes(
    previous: &Snapshot,
    snapshot: &mut Snapshot,
    changes: &mut Changes,
    same: &BTreeSet<(String, String)>,
) {
    let dates = Dates::of_run(&snapshot.edition);
    changes.changed.retain_mut(|change| {
        let id = change.item.id.clone();
        change.details.retain(|detail| {
            let taken_back = same.contains(&(id.clone(), detail.name.clone()));
            if taken_back {
                let earlier = previous.items.iter().find(|item| item.id == id);
                let recorded = snapshot.items.iter_mut().find(|item| item.id == id);
                for item in recorded.into_iter().chain([&mut change.item]) {
                    if let Some(earlier) = earlier {
                        restore_detail(item, earlier, &detail.name);
                    }
                    // It is one more page that gives the earlier value.
                    note_date(item, &detail.name, &detail.after, dates);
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

/// Make the detail `name` of `item` what it is in `earlier`.
fn restore_detail(item: &mut TrackItem, earlier: &TrackItem, name: &str) {
    fn restore<V: Clone>(to: &mut BTreeMap<String, V>, from: &BTreeMap<String, V>, name: &str) {
        match from.get(name) {
            Some(value) => to.insert(name.to_string(), value.clone()),
            None => to.remove(name),
        };
    }
    restore(&mut item.details, &earlier.details, name);
    restore(&mut item.detail_dates, &earlier.detail_dates, name);
    restore(&mut item.detail_floors, &earlier.detail_floors, name);
    restore(&mut item.replaced_values, &earlier.replaced_values, name);
}

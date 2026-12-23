//! Looking up again the earlier items that a run's search did not find.
//!
//! An item is looked up in rounds: its own page is read again, without regard to
//! `--age`, then the depth's extra searches are made, which keep to it. Each
//! round fetches for all items first and lets the model read the pages after
//! that, so that the web time is spent on the web only.
//!
//! What the pages say is not weighed here: every page goes to
//! [`compare`](super::compare), whose rules for dates decide. An item that was
//! not looked up fully, because the time or the searches ran out or a search
//! failed, and of which nothing was found, gets no result: it must not count as
//! missed.
//!
//! Depends on [`super::extract`] for reading a page about one item.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use codemason_tools_extended::masterfetch::fetch_slots::{FetchSlot, FetchSlots};
use futures::{StreamExt, stream};

use super::extract::{Reader, Reading};
use super::{Found, Matched, Recheck, TrackItem, parse_day};
use crate::extract::EXTRACT_CONCURRENCY;
use crate::recipe::depth_plan::TrackPlan;
use crate::recipe::evidence::{Evidence, VALUE_CHARS};
use crate::recipe::markdown::web_address;
use crate::recipe::model::RecipeError;
use crate::recipe::run::RecipeContext;
use crate::recipe::web::{WebLog, page_label, query};
use crate::source::{Source, canonical_url};
use crate::web_gatherer::RefusalKind;

/// What the extra searches for an item add to its title, in this order.
const LOOK_FOR: [&str; 2] = ["latest news", "withdrawn discontinued replaced"];

/// Why the own page of an item is among the sources.
const OWN_PAGE: &str = "Page of an earlier item, read again";

/// The web time a run has left. It runs only while the run is on the web, not
/// while the model reads or the user reviews.
#[derive(Debug, Clone, Copy)]
pub(super) struct WebClock {
    /// `None` for no limit.
    left: Option<Duration>,
}

impl WebClock {
    /// A clock with `secs` seconds. `None` and 0 are no limit.
    pub(super) fn new(secs: Option<u64>) -> Self {
        let left = secs.filter(|secs| *secs > 0).map(Duration::from_secs);
        Self { left }
    }

    /// When web work that starts now must end, keeping `kept` of the time in
    /// reserve, from 0.0 to 1.0.
    pub(super) fn deadline(&self, kept: f64) -> Option<Instant> {
        let left = self.left?;
        Some(Instant::now() + left.mul_f64((1.0 - kept).clamp(0.0, 1.0)))
    }

    /// Take off the time since `started`.
    pub(super) fn spend(&mut self, started: Instant) {
        self.left = self.left.map(|left| left.saturating_sub(started.elapsed()));
    }
}

/// What looking items up again gave.
#[derive(Debug, Default)]
pub(super) struct Rechecked {
    /// The result for each item that was looked up, by id.
    pub(super) results: BTreeMap<String, Recheck>,
    /// The pages the model read.
    pub(super) pages: Vec<Source>,
    /// What was dropped or skipped on the way. Its items are in `results`.
    pub(super) reading: Reading,
}

/// One item on its way through the rounds.
struct Lookup<'a> {
    item: &'a TrackItem,
    /// Pages fetched and not yet read by the model.
    fetched: Vec<Source>,
    /// Pages the model read.
    read: Vec<Source>,
    reading: Reading,
    /// Time ran out, a search was refused or failed, or the model failed, so
    /// finding nothing means nothing.
    unfinished: bool,
}

/// Looks earlier items up again.
pub(super) struct Rechecker<'a> {
    pub(super) ctx: &'a RecipeContext<'a>,
    pub(super) log: &'a WebLog,
    pub(super) reader: Reader<'a>,
    pub(super) limits: &'a TrackPlan,
    /// The pages this run has read already.
    pub(super) pages: &'a [Source],
}

impl Rechecker<'_> {
    /// Look `items` up again. All that a page says but the last report goes
    /// into `matched`, and the last one is the item's result.
    ///
    /// # Arguments
    /// * `clock` - the web time left.
    /// * `progress` - called with the items that are done and those to do, at
    ///   the start with 0. An item is done after its last round.
    ///
    /// # Errors
    /// [`RecipeError::Cancelled`] when the run is stopped. A page or an ask
    /// that fails does not stop the others.
    pub(super) async fn recheck(
        &self,
        items: &[&TrackItem],
        matched: &mut Matched,
        clock: &mut WebClock,
        progress: impl Fn(usize, usize) + Send + Sync,
    ) -> Result<Rechecked, RecipeError> {
        let searches = self.limits.recheck_searches > 0;
        let total = items.len();
        progress(0, total);
        let done = AtomicUsize::new(0);
        let step = || progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
        let not_yet = || ();

        let (started, deadline) = (Instant::now(), clock.deadline(0.0));
        // Pushed in loops: with a closure the compiler cannot see that the
        // future is `Send`.
        let mut own = Vec::new();
        let places = FetchSlots::new(EXTRACT_CONCURRENCY);
        for item in items {
            own.push(self.fetch_own(item, deadline, places.slot()));
        }
        // All are polled: a page that waits for its site has no place.
        let own = stream::iter(own).buffered(total.max(1));
        let mut lookups: Vec<Lookup<'_>> = self.ctx.model.unless_cancelled(own.collect()).await?;
        clock.spend(started);
        lookups = if searches {
            self.read_all(lookups, &not_yet).await?
        } else {
            self.read_all(lookups, &step).await?
        };

        if searches {
            let (started, deadline) = (Instant::now(), clock.deadline(0.0));
            let mut found = Vec::new();
            for lookup in lookups {
                found.push(self.search(lookup, deadline));
            }
            let found = stream::iter(found).buffered(EXTRACT_CONCURRENCY);
            lookups = self.ctx.model.unless_cancelled(found.collect()).await?;
            clock.spend(started);
            lookups = self.read_all(lookups, &step).await?;
        }

        let mut all = Rechecked::default();
        for lookup in lookups {
            all.pages.extend(lookup.read);
            all.reading.unquoted.extend(lookup.reading.unquoted);
            for site in lookup.reading.skipped {
                if !all.reading.skipped.contains(&site) {
                    all.reading.skipped.push(site);
                }
            }
            let mut found = lookup.reading.found;
            let result = match found.pop() {
                Some(last) => as_result(last),
                None if lookup.unfinished => continue,
                None => Recheck::NotConfirmed,
            };
            let id = &lookup.item.id;
            if !found.is_empty() {
                matched.known.push((id.clone(), found));
            }
            all.results.insert(id.clone(), result);
        }
        Ok(all)
    }

    /// Fetch the item's own page again, unless this run has it already.
    /// A page that the rules of its site close says nothing about the item.
    async fn fetch_own<'i>(
        &self,
        item: &'i TrackItem,
        deadline: Option<Instant>,
        slot: FetchSlot,
    ) -> Lookup<'i> {
        let mut lookup = Lookup {
            item,
            fetched: Vec::new(),
            read: Vec::new(),
            reading: Reading::default(),
            unfinished: false,
        };
        let Some(own) = own_page(item) else {
            return lookup;
        };
        let url = canonical_url(&own.url);
        let known = self
            .pages
            .iter()
            .find(|page| canonical_url(page.path_or_url()) == url);
        if let Some(page) = known {
            lookup.fetched.push(page.clone());
            return lookup;
        }
        if self.log.time_is_over(deadline) {
            lookup.unfinished = true;
            return lookup;
        }
        let fetch = self.ctx.web.fetch_url_in(&own.url, &slot);
        let fetched = match deadline {
            Some(end) => tokio::time::timeout_at(end.into(), fetch).await,
            None => Ok(fetch.await),
        };
        match fetched {
            Ok(Ok((mut page, _))) => {
                page.set_relevance(OWN_PAGE);
                self.log.page_read(&own.url);
                lookup.fetched.push(page);
            }
            Ok(Err(e)) => {
                let (url, why) = (own.url.clone(), format!("{e:#}"));
                match RefusalKind::of(&e) {
                    Some(kind) => self.log.page_refused(url, kind, why),
                    None => self.log.page_failed(url, why),
                }
            }
            Err(_) => {
                self.log.time_is_over(deadline);
                lookup.unfinished = true;
            }
        }
        lookup
    }

    /// Make the extra searches for the item, one page for each.
    async fn search<'i>(&self, mut lookup: Lookup<'i>, deadline: Option<Instant>) -> Lookup<'i> {
        if self.log.time_is_over(deadline) {
            lookup.unfinished = true;
            return lookup;
        }
        let title = &lookup.item.title;
        let queries: Vec<String> = LOOK_FOR
            .iter()
            .take(self.limits.recheck_searches)
            .map(|words| query(&[title, words]))
            .map(|text| text.chars().take(VALUE_CHARS).collect())
            .collect();
        let pass = self.log.pass(&self.ctx.web, title, &queries, 1, deadline);
        let pass = pass.await;
        lookup.unfinished |= pass.incomplete || self.log.time_is_over(deadline);
        let read = |page: &Source| {
            let url = canonical_url(page.path_or_url());
            let mut read = lookup.read.iter();
            read.any(|own| canonical_url(own.path_or_url()) == url)
        };
        let new: Vec<Source> = pass.pages.into_iter().filter(|page| !read(page)).collect();
        lookup.fetched = new;
        lookup
    }

    /// Let the model read what was fetched.
    async fn read_all<'i>(
        &self,
        lookups: Vec<Lookup<'i>>,
        step: &(impl Fn() + Sync),
    ) -> Result<Vec<Lookup<'i>>, RecipeError> {
        let mut asks = Vec::new();
        for lookup in lookups {
            asks.push(self.read(lookup));
        }
        let mut asks = stream::iter(asks).buffered(EXTRACT_CONCURRENCY);
        let mut read = Vec::new();
        while let Some(lookup) = asks.next().await {
            read.push(lookup?);
            step();
        }
        Ok(read)
    }

    async fn read<'i>(&self, mut lookup: Lookup<'i>) -> Result<Lookup<'i>, RecipeError> {
        for page in std::mem::take(&mut lookup.fetched) {
            match self.reader.read_about(&page, lookup.item).await {
                Ok(reading) => {
                    lookup.reading.found.extend(reading.found);
                    lookup.reading.unquoted.extend(reading.unquoted);
                }
                Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
                Err(e) => {
                    tracing::warn!(error = %e, "research: a page about an item was not read");
                    let site = page_label(page.path_or_url());
                    lookup.reading.skipped.push(site);
                    lookup.unfinished = true;
                }
            }
            lookup.read.push(page);
        }
        Ok(lookup)
    }
}

/// `found` as the result of a lookup.
fn as_result(found: Found) -> Recheck {
    if found.ended {
        Recheck::Ended(found.evidence)
    } else {
        Recheck::Confirmed(found)
    }
}

/// The page to read again for `item`: of those that report it, or else that give
/// its details, the latest one on the web.
fn own_page(item: &TrackItem) -> Option<&Evidence> {
    let latest = |pages: Vec<&'_ Evidence>| -> Option<usize> {
        let day = |page: &Evidence| page.published.as_deref().and_then(parse_day);
        let on_web = pages.iter().enumerate();
        let on_web = on_web.filter(|(_, page)| web_address(&page.url).is_some());
        on_web.max_by_key(|(_, page)| day(page)).map(|(at, _)| at)
    };
    let reports: Vec<&Evidence> = item.evidence.iter().collect();
    let details: Vec<&Evidence> = item.details.values().collect();
    [reports, details]
        .into_iter()
        .find_map(|pages| latest(pages.clone()).map(|at| pages[at]))
}

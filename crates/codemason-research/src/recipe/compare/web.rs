//! The web work of a whole comparison: its searches, its pages and its counts.
//!
//! Finding the options, reading about them and filling the gaps are separate
//! gather passes. [`WebLog`] runs each one and adds it to the run's totals, so
//! that the counts on the card go on from pass to pass and a page met twice
//! counts once.
//!
//! Depends on [`crate::web_gatherer`] for the passes.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::discover::{OUTSIDE_SPAN, PAGES_FAILED, PAGES_READ, page_label};
use crate::recipe::events::RecipeEvent;
use crate::session::{SessionEvent, SessionObserver};
use crate::source::{Source, canonical_url};
use crate::web_gatherer::{FixedQueries, GatherEvent, GatherObserver, WebGatherer};

/// A page that was found and not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Dropped {
    pub(super) url: String,
    pub(super) reason: String,
}

/// What all passes of a run did so far. Pages are kept by their
/// [`canonical_url`].
#[derive(Debug, Clone, Default)]
pub(super) struct WebTotals {
    pub(super) read: HashSet<String>,
    pub(super) failed: HashSet<String>,
    /// Left out by `--age`.
    pub(super) outside: HashSet<String>,
    /// Every page not used, each once, in the order met.
    pub(super) dropped: Vec<Dropped>,
    /// The searches asked for, in the order they ended.
    pub(super) searches: Vec<String>,
    /// A pass ended early, or was not made, because the web time was over.
    pub(super) out_of_time: bool,
    /// A search was not made because `--max-search-calls` was reached.
    pub(super) out_of_searches: bool,
    /// A search failed.
    pub(super) search_failed: bool,
}

impl WebTotals {
    fn drop_page(&mut self, url: String, reason: String) {
        let page = canonical_url(&url);
        if !self.dropped.iter().any(|d| canonical_url(&d.url) == page) {
            self.dropped.push(Dropped { url, reason });
        }
    }
}

/// What one pass gave.
#[derive(Debug, Default)]
pub(super) struct Pass {
    /// The pages read, in search order.
    pub(super) pages: Vec<Source>,
    /// Pages left out by `--age`.
    pub(super) outside: usize,
    /// Every search gave an answer, and none gave a hit.
    pub(super) no_hits: bool,
    /// Searches failed and there was no hit at all.
    pub(super) failed: bool,
}

/// Runs the gather passes of one comparison and counts what they do.
pub(super) struct WebLog {
    observer: Arc<dyn SessionObserver>,
    totals: Mutex<WebTotals>,
}

impl WebLog {
    /// A log that starts at 0 and reports to `observer`.
    pub(super) fn new(observer: Arc<dyn SessionObserver>) -> Self {
        Self {
            observer,
            totals: Mutex::default(),
        }
    }

    /// The totals so far.
    pub(super) fn totals(&self) -> WebTotals {
        self.lock().clone()
    }

    /// Whether the run's web time is over. If it is, the totals say so: ask
    /// only when there is web work left to do.
    pub(super) fn time_is_over(&self, deadline: Option<Instant>) -> bool {
        let over = deadline.is_some_and(|deadline| deadline <= Instant::now());
        if over {
            self.lock().out_of_time = true;
        }
        over
    }

    /// Search `queries` and read the pages, `per_query` for each.
    ///
    /// # Arguments
    /// * `web` - the run's gatherer. Its query source and volume cap are
    ///   replaced here.
    /// * `about` - what the pass is about, for the gatherer's log.
    /// * `deadline` - when the run's web time is over. No pass starts after it.
    pub(super) async fn pass(
        &self,
        web: &WebGatherer,
        about: &str,
        queries: &[String],
        per_query: usize,
        deadline: Option<Instant>,
    ) -> Pass {
        if self.time_is_over(deadline) {
            return Pass::default();
        }
        let per_query = per_query.max(1);
        let mut web = web
            .clone()
            .with_decomposer(Arc::new(FixedQueries::new(queries.to_vec())))
            .with_volume_cap(Some(per_query));
        if deadline.is_some() {
            web = web.with_phase_deadline(deadline);
        }
        let progress = PassProgress {
            log: self,
            searched: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        };
        let result = web
            .gather_with_observer(about, per_query * queries.len(), Some(&progress))
            .await;
        let failed = progress.failed.load(Ordering::Relaxed);
        let result = match result {
            Ok(result) => result,
            Err(e) => {
                tracing::warn!(error = %e, "research: a search could not start");
                self.lock().search_failed = true;
                return Pass {
                    failed: true,
                    ..Pass::default()
                };
            }
        };
        self.time_is_over(deadline);
        let mut totals = self.lock();
        if !result.outside_urls.is_empty() {
            let pages = result.outside_urls.iter().map(|url| canonical_url(url));
            totals.outside.extend(pages);
            self.count(OUTSIDE_SPAN, totals.outside.len());
        }
        drop(totals);
        Pass {
            // The search tool is given the cut-off date too, so with `--age` a
            // complete search with no hit means that nothing is recent enough.
            no_hits: result.considered_count == 0
                && progress.searched.load(Ordering::Relaxed) == queries.len()
                && !progress.stopped.load(Ordering::Relaxed),
            failed: failed && result.sources.is_empty(),
            outside: result.outside_window,
            pages: result.sources,
        }
    }

    /// Show `text` as what the run is doing.
    pub(super) fn now(&self, text: impl Into<String>) {
        let (text, waiting) = (text.into(), false);
        self.send(RecipeEvent::Now { text, waiting });
    }

    fn count(&self, label: &str, count: usize) {
        let label = label.to_string();
        self.send(RecipeEvent::Tally { label, count });
    }

    fn send(&self, event: RecipeEvent) {
        self.observer.on_event(SessionEvent::Recipe(event));
    }

    fn lock(&self) -> MutexGuard<'_, WebTotals> {
        self.totals.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Turns one pass's events into the run's counts and the "now" line.
struct PassProgress<'a> {
    log: &'a WebLog,
    /// Searches that ended.
    searched: AtomicUsize,
    /// A search failed or was not made.
    stopped: AtomicBool,
    /// Searches failed and there was no hit.
    failed: AtomicBool,
}

impl GatherObserver for PassProgress<'_> {
    // The counts are sent under the lock, so that they arrive in order.
    fn on_event(&self, event: GatherEvent) {
        match event {
            GatherEvent::SourceCaptured { url, .. } => {
                self.log.now(format!("reading {}", page_label(&url)));
                let mut totals = self.log.lock();
                if totals.read.insert(canonical_url(&url)) {
                    self.log.count(PAGES_READ, totals.read.len());
                }
            }
            GatherEvent::FetchFailed { url, error } => {
                let mut totals = self.log.lock();
                if totals.failed.insert(canonical_url(&url)) {
                    self.log.count(PAGES_FAILED, totals.failed.len());
                }
                totals.drop_page(url, error);
            }
            GatherEvent::SourceExcluded { url, reason } => self.log.lock().drop_page(url, reason),
            GatherEvent::QuerySearched { query } => {
                self.searched.fetch_add(1, Ordering::Relaxed);
                self.log.lock().searches.push(query);
            }
            GatherEvent::SearchFailed { .. } => {
                self.stopped.store(true, Ordering::Relaxed);
                self.failed.store(true, Ordering::Relaxed);
                self.log.lock().search_failed = true;
            }
            GatherEvent::SearchPartiallyFailed { .. } => self.log.lock().search_failed = true,
            GatherEvent::SearchBudgetExhausted { .. } => {
                self.stopped.store(true, Ordering::Relaxed);
                self.log.lock().out_of_searches = true;
            }
            GatherEvent::QueriesDecomposed { .. }
            | GatherEvent::SearchReturnedNoHits
            | GatherEvent::SearchRetrying { .. }
            | GatherEvent::WidthSweepSummary { .. }
            | GatherEvent::VaultSufficient { .. }
            | GatherEvent::PhaseStarted { .. }
            | GatherEvent::PhaseTimedOut { .. }
            | GatherEvent::ProviderCallsSummary { .. }
            | GatherEvent::VaultStoreFailed { .. } => {}
        }
    }
}

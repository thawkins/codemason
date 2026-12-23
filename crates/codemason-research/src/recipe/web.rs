//! The web work of a whole recipe run: its searches, its pages and its counts.
//!
//! A run makes several gather passes: to find the options of a comparison and
//! to read about them, or to find a tracker's items and to look one up again.
//! [`WebLog`] runs each one and adds it to the run's totals, so that the counts
//! on the card go on from pass to pass and a page met twice counts once. What
//! the totals hold also goes into the report's notes and its CORPA companion.
//!
//! Depends on [`crate::web_gatherer`] for the passes.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::events::RecipeEvent;
use super::evidence::site_of;
use super::markdown::page_text;
use super::run::{Card, RecipeContext};
use crate::session::{SessionEvent, SessionObserver};
use crate::source::{Source, canonical_url};
use crate::web_gatherer::{FixedQueries, GatherEvent, GatherObserver, RefusalKind, WebGatherer};

/// The [`RecipeEvent::Tally`](crate::recipe::RecipeEvent::Tally) label of pages read.
pub const PAGES_READ: &str = "pages read";
/// The [`RecipeEvent::Tally`](crate::recipe::RecipeEvent::Tally) label of pages that could not be fetched.
pub const PAGES_FAILED: &str = "failed";
/// The [`RecipeEvent::Tally`](crate::recipe::RecipeEvent::Tally) label of pages
/// not read because of the site's robots.txt or agents.txt.
pub const PAGES_REFUSED: &str = "not allowed by the site";
/// The [`RecipeEvent::Tally`](crate::recipe::RecipeEvent::Tally) label of pages
/// not read because the site's robots.txt or agents.txt could not be read.
pub const RULES_UNREADABLE: &str = "site rules not readable";
/// The [`RecipeEvent::Tally`](crate::recipe::RecipeEvent::Tally) label of pages left out by `--age`.
pub const OUTSIDE_SPAN: &str = "outside the time span";

/// How a page is called on the card and in notes: by its site.
pub(super) fn page_label(url: &str) -> String {
    Some(site_of(url))
        .filter(|site| !site.is_empty())
        .unwrap_or_else(|| "a page".to_string())
}

/// `parts` as one search. Names are cleaned for a table cell, and the escape
/// of a pipe means nothing to a search engine.
pub(super) fn query(parts: &[&str]) -> String {
    let text = parts.join(" ").replace("\\|", " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A page that was found and not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Dropped {
    pub(super) url: String,
    pub(super) reason: String,
}

/// The pages that the rules of their sites closed, each once, for the card.
#[derive(Debug, Clone, Default)]
pub(super) struct RefusedCount {
    met: HashSet<String>,
    not_allowed: usize,
    unreadable: usize,
}

impl RefusedCount {
    /// Count the page at `url`.
    ///
    /// # Returns
    /// The label of its tally with the new count, or `None` when it was counted
    /// already.
    pub(super) fn add(&mut self, url: &str, kind: RefusalKind) -> Option<(&'static str, usize)> {
        if !self.met.insert(canonical_url(url)) {
            return None;
        }
        let (label, count) = match kind {
            RefusalKind::NotAllowed => (PAGES_REFUSED, &mut self.not_allowed),
            RefusalKind::RulesUnreadable => (RULES_UNREADABLE, &mut self.unreadable),
        };
        *count += 1;
        Some((label, *count))
    }

    /// Whether no page was refused.
    pub(super) fn is_empty(&self) -> bool {
        self.met.is_empty()
    }
}

/// What all passes of a run did so far. Pages are kept by their
/// [`canonical_url`].
#[derive(Debug, Clone, Default)]
pub(super) struct WebTotals {
    pub(super) read: HashSet<String>,
    pub(super) failed: HashSet<String>,
    /// Not requested because of the rules of their sites.
    pub(super) refused: RefusedCount,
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

/// Sentences about the pages and searches the run went without.
pub(super) fn limits_met(ctx: &RecipeContext<'_>, totals: &WebTotals) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(window) = ctx.web.age_window().filter(|_| !totals.outside.is_empty()) {
        let left_out = match totals.outside.len() {
            1 => "1 page was left out, because it was".to_string(),
            pages => format!("{pages} pages were left out, because they were"),
        };
        notes.push(format!(
            "{left_out} published before {} or without a date.",
            window.cutoff_date()
        ));
    }
    if totals.out_of_time {
        notes.push(
            "The time limit for the web was reached, so not every page was read. A longer \
             `--web-time` or a deeper run reads more."
                .to_string(),
        );
    }
    if let Some(limit) = ctx.searches.limit().filter(|_| totals.out_of_searches) {
        notes.push(format!(
            "The limit of {limit} searches was reached, so not every search was made."
        ));
    }
    notes.extend(ctx.web.run_notes());
    notes
}

/// The run's searches and the pages it did not use, for the CORPA companion.
pub(super) fn corpa_sections(totals: &WebTotals, searches: usize, cloak: bool) -> String {
    let mut out = format!("## Search Log\n\nSearches made: {searches}.\n\n");
    if totals.out_of_searches {
        out.push_str("The search limit was reached, so not every search below was made.\n\n");
    }
    for query in &totals.searches {
        out.push_str(&format!("- {}\n", page_text(query, cloak)));
    }
    if totals.searches.is_empty() {
        out.push_str("_(none)_\n");
    }
    out.push_str("\n## Dropped Pages\n\n");
    if totals.dropped.is_empty() {
        out.push_str("_(none)_\n\n");
        return out;
    }
    out.push_str("| Page | Why |\n|---|---|\n");
    for page in &totals.dropped {
        let address = page_text(&page.url, cloak);
        // The error of a failed fetch can hold the address again.
        let reason = page_text(&page.reason, cloak);
        out.push_str(&format!("| {address} | {reason} |\n"));
    }
    out.push('\n');
    out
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
    /// A search failed or was not made, so a page can be missing for want of
    /// an answer.
    pub(super) incomplete: bool,
}

/// Runs the gather passes of one run and counts what they do.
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
        self.pass_in(None, web, about, queries, per_query, deadline)
            .await
    }

    /// [`Self::pass`], with its searches counted on the stage `stage`.
    pub(super) async fn pass_in(
        &self,
        stage: Option<usize>,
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
            stage: stage.map(|index| (index, queries.len())),
            searched: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            partly_failed: AtomicBool::new(false),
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
                    incomplete: true,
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
            incomplete: progress.stopped.load(Ordering::Relaxed)
                || progress.partly_failed.load(Ordering::Relaxed),
            outside: result.outside_window,
            pages: result.sources,
        }
    }

    // The counts are sent under the lock, so that they arrive in order.

    /// The page `url` was read.
    pub(super) fn page_read(&self, url: &str) {
        self.now(format!("reading {}", page_label(url)));
        let mut totals = self.lock();
        if totals.read.insert(canonical_url(url)) {
            self.count(PAGES_READ, totals.read.len());
        }
    }

    /// The page `url` could not be read because of `error`.
    pub(super) fn page_failed(&self, url: String, error: String) {
        let mut totals = self.lock();
        if totals.failed.insert(canonical_url(&url)) {
            self.count(PAGES_FAILED, totals.failed.len());
        }
        totals.drop_page(url, error);
    }

    /// The page `url` was not requested, because of a rule file of its site that
    /// `reason` names.
    pub(super) fn page_refused(&self, url: String, kind: RefusalKind, reason: String) {
        let mut totals = self.lock();
        if let Some((label, count)) = totals.refused.add(&url, kind) {
            self.count(label, count);
        }
        totals.drop_page(url, reason);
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
    /// The stage to count the searches on, and how many there are.
    stage: Option<(usize, usize)>,
    /// Searches that ended.
    searched: AtomicUsize,
    /// A search failed or was not made.
    stopped: AtomicBool,
    /// Searches failed and there was no hit.
    failed: AtomicBool,
    /// Some searches failed, and others had hits.
    partly_failed: AtomicBool,
}

impl GatherObserver for PassProgress<'_> {
    fn on_event(&self, event: GatherEvent) {
        match event {
            GatherEvent::SourceCaptured { url, .. } => self.log.page_read(&url),
            GatherEvent::FetchFailed { url, error } => self.log.page_failed(url, error),
            GatherEvent::PageRefused { url, kind, reason } => {
                self.log.page_refused(url, kind, reason);
            }
            GatherEvent::SourceExcluded { url, reason } => self.log.lock().drop_page(url, reason),
            GatherEvent::QuerySearched { query } => {
                let mut totals = self.log.lock();
                let done = self.searched.fetch_add(1, Ordering::Relaxed) + 1;
                totals.searches.push(query);
                if let Some((index, total)) = self.stage {
                    Card::new(self.log.observer.clone()).count(index, done, total);
                }
            }
            GatherEvent::SearchFailed { .. } => {
                self.stopped.store(true, Ordering::Relaxed);
                self.failed.store(true, Ordering::Relaxed);
                self.log.lock().search_failed = true;
            }
            GatherEvent::SearchPartiallyFailed { .. } => {
                self.partly_failed.store(true, Ordering::Relaxed);
                self.log.lock().search_failed = true;
            }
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

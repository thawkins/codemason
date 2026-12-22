//! Finding the options of a comparison on the web, and picking the list.
//!
//! [`discover`] runs the stage. Its rules are pure functions: [`tally`] counts
//! the sites behind each option, and [`apply_picks`] turns the model's picks
//! into the list, which holds only options that the user or a page named.
//!
//! Depends on [`crate::web_gatherer`] for the pages.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use futures::{StreamExt, TryStreamExt};
use serde::Deserialize;

use super::understand::{DEFAULT_RANKING, described};
use super::{Brief, REPLY_RULES, fenced, name_key, names_in};
use crate::recipe::depth_plan::{ComparePlan, MAX_ALTERNATIVES};
use crate::recipe::events::RecipeEvent;
use crate::recipe::evidence::{Evidence, VALUE_CHARS, clean_name, fenced_page, site_of};
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::recipe::setup::Alternative;
use crate::session::{SessionEvent, SessionObserver};
use crate::source::Source;
use crate::web_gatherer::{FixedQueries, GatherEvent, GatherObserver, WebGatherer};

/// The [`RecipeEvent::Tally`] label of pages read.
pub const PAGES_READ: &str = "pages read";
/// The [`RecipeEvent::Tally`] label of pages that could not be fetched.
pub const PAGES_FAILED: &str = "failed";
/// The [`RecipeEvent::Tally`] label of pages left out by `--age`.
pub const OUTSIDE_SPAN: &str = "outside the time span";

/// Pages whose options are extracted at the same time.
const PAGES_AT_ONCE: usize = 4;

/// The most candidates the model picks from: the best backed ones.
const LISTED_CANDIDATES: usize = 60;

/// An option that at least one page names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Its name as the first page that names it has it.
    pub name: String,
    /// One quote for each time a page names it.
    pub evidence: Vec<Evidence>,
}

impl Candidate {
    /// The sites behind it, each once. A page without a site counts for none.
    #[must_use]
    pub fn sites(&self) -> BTreeSet<&str> {
        sites_of(&self.evidence)
    }
}

fn sites_of<'a>(evidence: impl IntoIterator<Item = &'a Evidence>) -> BTreeSet<&'a str> {
    evidence
        .into_iter()
        .map(|evidence| evidence.site.as_str())
        .filter(|site| !site.is_empty())
        .collect()
}

/// One option as the model picks it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pick {
    /// The model's name for it. It is never shown: it only says which of the
    /// user's own options the pick is about, if any.
    pub name: String,
    /// The entries of the tally that are spellings of it, by index.
    pub merged: Vec<usize>,
}

/// What [`discover`] found.
#[derive(Debug, Clone)]
pub struct Discovery {
    /// The options to compare, at least two: the user's first, then the best
    /// picks.
    pub chosen: Vec<Alternative>,
    /// Options found but not chosen.
    pub also_seen: Vec<Alternative>,
    /// The queries searched. Empty when no search was needed.
    pub queries: Vec<String>,
    /// The pages read, in search order.
    pub pages: Vec<Source>,
    /// Pages left out by `--age`.
    pub outside_span: usize,
    /// Plain sentences for the report. [`Brief::notes`] are not repeated here.
    pub notes: Vec<String>,
}

/// Group what the pages name into candidates: most separate sites first, then
/// by name. Names are the same when their [`name_key`] is.
///
/// # Arguments
/// * `found` - each name a page gave, with its quote.
#[must_use]
pub fn tally(found: Vec<(String, Evidence)>) -> Vec<Candidate> {
    let mut by_key: BTreeMap<String, Candidate> = BTreeMap::new();
    for (name, evidence) in found {
        let key = name_key(&name);
        if key.is_empty() {
            continue;
        }
        by_key
            .entry(key)
            .or_insert_with(|| Candidate {
                name,
                evidence: Vec::new(),
            })
            .evidence
            .push(evidence);
    }
    let mut candidates: Vec<Candidate> = by_key.into_values().collect();
    // Stable, so candidates with as many sites stay in the order of their keys.
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.sites().len()));
    candidates
}

/// Whether options must be searched for: the prompt names fewer than two, or
/// asks for more than it names. A full list has no room for more.
#[must_use]
pub fn needs_search(brief: &Brief) -> bool {
    let named = brief.named.len();
    named < MAX_ALTERNATIVES
        && (named < 2 || brief.open_ended || brief.count.is_some_and(|count| count > named))
}

/// How many options the comparison holds: the number in the prompt, else the
/// depth's, never fewer than the user named and never above
/// [`MAX_ALTERNATIVES`]. It takes two to compare, so "the top 1" gives 2. The
/// user's own options are part of the number.
#[must_use]
pub fn options_wanted(brief: &Brief, plan: &ComparePlan) -> usize {
    brief
        .count
        .unwrap_or(plan.alternatives)
        .max(brief.named.len())
        .clamp(2, MAX_ALTERNATIVES)
}

/// The options to compare, and those seen but not chosen.
///
/// The user's options come first and are always kept. Then come the picks, in
/// the model's order, and last the rest of the tally until the list is full.
/// An index that is not in the tally is ignored, an index used twice counts
/// for the first pick only, and a pick left without an index is dropped: no
/// page named it.
///
/// # Arguments
/// * `tally` - the options the pages name.
/// * `picks` - the model's picks among them, best first.
/// * `brief` - the prompt as read, for the user's options.
/// * `wanted` - how many options to choose.
#[must_use]
pub fn apply_picks(
    tally: &[Candidate],
    picks: &[Pick],
    brief: &Brief,
    wanted: usize,
) -> (Vec<Alternative>, Vec<Alternative>) {
    // Who has each entry of the tally: a place in `options`, once it is taken.
    let mut taken: Vec<Option<usize>> = vec![None; tally.len()];
    // Each option's name, whether it is the user's, and its tally entries.
    let mut options: Vec<(&str, bool, Vec<usize>)> = Vec::new();
    // The user's options take their own entries before any pick can.
    for name in brief.named.iter().take(MAX_ALTERNATIVES) {
        let key = name_key(name);
        let mut entries = Vec::new();
        for (index, candidate) in tally.iter().enumerate() {
            if taken[index].is_none() && name_key(&candidate.name) == key {
                taken[index] = Some(options.len());
                entries.push(index);
            }
        }
        options.push((name, true, entries));
    }
    let named = options.len();
    for pick in picks {
        let key = name_key(&pick.name);
        let of_user = options[..named]
            .iter()
            .position(|(name, ..)| name_key(name) == key)
            .or_else(|| {
                let owners = pick.merged.iter().filter_map(|i| *taken.get(*i)?);
                owners.into_iter().find(|owner| *owner < named)
            });
        let option = of_user.unwrap_or(options.len());
        let mut entries = Vec::new();
        for &index in &pick.merged {
            if let Some(free @ None) = taken.get_mut(index) {
                *free = Some(option);
                entries.push(index);
            }
        }
        match (of_user, entries.iter().min()) {
            (Some(option), _) => options[option].2.extend(entries),
            // The best backed spelling is the one shown.
            (None, Some(&best)) => options.push((&tally[best].name, false, entries)),
            (None, None) => {}
        }
    }
    for (index, candidate) in tally.iter().enumerate() {
        if taken[index].is_none() {
            options.push((&candidate.name, false, vec![index]));
        }
    }
    let mut chosen: Vec<Alternative> = options
        .into_iter()
        .map(|(name, yours, entries)| {
            let sites = sites_of(entries.iter().flat_map(|index| &tally[*index].evidence));
            Alternative {
                name: name.to_string(),
                sites: sites.len(),
                yours,
                named_by: sites.into_iter().map(str::to_string).collect(),
            }
        })
        .collect();
    let places = wanted.min(MAX_ALTERNATIVES).max(named).min(chosen.len());
    let also_seen = chosen.split_off(places);
    (chosen, also_seen)
}

/// Find the options to compare.
///
/// Searches, reads the pages, takes the options each page recommends, counts
/// the sites behind them and lets the model pick among them. When
/// [`needs_search`] says no, the user's options are returned as they are, with
/// no search and no ask.
///
/// Progress goes to `observer` as [`RecipeEvent::Now`] lines and the tallies
/// [`PAGES_READ`], [`PAGES_FAILED`] and [`OUTSIDE_SPAN`], counted from 0. The
/// stage itself is the caller's to open and close.
///
/// # Arguments
/// * `web` - the gatherer, with the run's settings, deadline and search budget
///   but without a vault, which would answer in place of the search, or a page
///   summarizer, which would leave no page text to quote. Its query source and
///   volume cap are replaced here.
/// * `model` - the run's model.
/// * `brief` - the prompt as read.
/// * `plan` - the depth's limits.
/// * `observer` - receives the progress.
///
/// When the web gives no option and the user named at least two, those are the
/// result, with a note that says why nothing was added.
///
/// # Errors
/// [`RecipeError::Cancelled`] as soon as the run is stopped, whatever was
/// found, and the errors of [`RecipeModel::ask_json`] for the queries and the
/// picks. With fewer than two options named by the user also
/// [`RecipeError::NothingInWindow`] when `--age` left no page,
/// [`RecipeError::NoPages`] when there is none for another reason,
/// [`RecipeError::NoOptions`] when the pages name no option,
/// [`RecipeError::OneOption`] when there is only one in all, and the error of
/// the first page when extraction fails on every page. A page that fails
/// beside others that do not is skipped with a note.
pub async fn discover(
    web: &WebGatherer,
    model: &RecipeModel,
    brief: &Brief,
    plan: &ComparePlan,
    observer: &Arc<dyn SessionObserver>,
) -> Result<Discovery, RecipeError> {
    // Also ends a search that is under way, and comes before a result.
    model
        .unless_cancelled(find_options(web, model, brief, plan, observer))
        .await?
}

/// [`discover`] without its watch on the run's cancel handle.
async fn find_options(
    web: &WebGatherer,
    model: &RecipeModel,
    brief: &Brief,
    plan: &ComparePlan,
    observer: &Arc<dyn SessionObserver>,
) -> Result<Discovery, RecipeError> {
    let wanted = options_wanted(brief, plan);
    if !needs_search(brief) {
        let (chosen, also_seen) = apply_picks(&[], &[], brief, wanted);
        return Ok(Discovery {
            chosen,
            also_seen,
            queries: Vec::new(),
            pages: Vec::new(),
            outside_span: 0,
            notes: Vec::new(),
        });
    }
    let queries = plan_queries(model, brief, plan.discovery_queries).await?;
    let (read, outside_span) = read_pages(web, brief, plan, &queries, observer).await;
    let mut notes = Vec::new();
    let mut found = Vec::new();
    let (pages, nothing) = match read {
        Err(e) => (Vec::new(), Some(e)),
        Ok(pages) => match extract_all(model, brief, &pages, &mut notes).await {
            Err(e @ (RecipeError::Cancelled | RecipeError::NoModel)) => return Err(e),
            Err(e) => (pages, Some(e)),
            Ok(options) if options.is_empty() => {
                let since = web.age_window().map(|window| window.cutoff_date());
                (pages, Some(RecipeError::NoOptions { since }))
            }
            Ok(options) => {
                found = options;
                (pages, None)
            }
        },
    };
    if let Some(e) = nothing {
        if brief.named.len() < 2 {
            return Err(e);
        }
        tracing::warn!(error = %e, "research: no options added to the user's");
        notes.push(format!(
            "No options were added to yours, because {}.",
            why_nothing(&e)
        ));
    }
    let tally = tally(found);
    let picks = if tally.is_empty() {
        Vec::new()
    } else {
        pick(model, brief, &tally, wanted).await?
    };
    let (chosen, also_seen) = apply_picks(&tally, &picks, brief, wanted);
    if let [only] = chosen.as_slice() {
        return Err(RecipeError::OneOption {
            name: only.name.clone(),
        });
    }
    if chosen.len() < wanted {
        let found = format!("Only {} options were found", chosen.len());
        notes.push(match brief.count {
            Some(_) => format!("{found}; you asked for {wanted}."),
            None => format!("{found}; a comparison at this depth looks for {wanted}."),
        });
    }
    Ok(Discovery {
        chosen,
        also_seen,
        queries,
        pages,
        outside_span,
        notes,
    })
}

/// Why discovery added nothing, for a note in the report. The model's own
/// message stays in the log.
fn why_nothing(error: &RecipeError) -> String {
    match error {
        RecipeError::NothingInWindow { since } => {
            format!("no page published since {since} was found")
        }
        RecipeError::NoOptions { since: Some(since) } => {
            format!("no page published since {since} names one")
        }
        RecipeError::NoOptions { since: None } | RecipeError::OneOption { .. } => {
            "no page names one".to_string()
        }
        RecipeError::BadReply { .. } | RecipeError::Model { .. } => {
            "the model could not list the options of any page".to_string()
        }
        RecipeError::NoPages
        | RecipeError::NoModel
        | RecipeError::Cancelled
        | RecipeError::Snapshot { .. }
        | RecipeError::Plan { .. }
        | RecipeError::Io(_) => "no page could be read".to_string(),
    }
}

/// The searches to run: the model's, at most `limit`, each kept to the
/// prompt's limits, or one built from the prompt when the model gives none.
async fn plan_queries(
    model: &RecipeModel,
    brief: &Brief,
    limit: usize,
) -> Result<Vec<String>, RecipeError> {
    let limit = limit.max(1);
    let system = format!("You write web search queries. {REPLY_RULES}");
    let prompt = format!(
        "Write up to {limit} different web search queries that find rankings, round-ups and \
         buying guides naming the options for this comparison. Keep every limit in every \
         query, and look for options by what they are ranked by. When the user already named \
         options, look for their competitors.\n\
         Reply with a JSON list of strings.\n\nThe comparison:\n{}",
        described(brief, "Already named", &brief.named),
    );
    let replied: Vec<String> = model
        .ask_json("planning the searches", &system, &prompt)
        .await?;
    let mut queries: Vec<String> = Vec::new();
    for query in replied {
        let words: Vec<&str> = query.split_whitespace().collect();
        let query: String = words.join(" ").chars().take(VALUE_CHARS).collect();
        if query.is_empty() {
            continue;
        }
        let query = within_limits(query, brief);
        if queries.len() < limit && !queries.contains(&query) {
            queries.push(query);
        }
    }
    if queries.is_empty() {
        let basis = match brief.ranked_by.as_str() {
            DEFAULT_RANKING => "best",
            basis => basis,
        };
        queries.push(within_limits(format!("{basis} {}", brief.subject), brief));
    }
    Ok(queries)
}

/// `query` with each limit of the prompt that it leaves out added to it.
fn within_limits(mut query: String, brief: &Brief) -> String {
    const SMALL_WORDS: &[&str] = &["a", "an", "the", "in", "on", "of", "for", "to", "with"];
    for limit in &brief.limits {
        // In lower case, because "UK" keeps to "in the uk".
        let searched = query.to_lowercase();
        let kept = limit
            .to_lowercase()
            .split_whitespace()
            .filter(|word| !SMALL_WORDS.contains(word))
            .all(|word| names_in(&searched, word));
        if !kept {
            query = format!("{query} {limit}");
        }
    }
    query
}

/// Search `queries` and read the pages. Returns them, or why there is none,
/// with the number of pages left out by `--age`.
async fn read_pages(
    web: &WebGatherer,
    brief: &Brief,
    plan: &ComparePlan,
    queries: &[String],
    observer: &Arc<dyn SessionObserver>,
) -> (Result<Vec<Source>, RecipeError>, usize) {
    let per_query = plan.discovery_pages.max(1);
    let web = web
        .clone()
        .with_decomposer(Arc::new(FixedQueries::new(queries.to_vec())))
        .with_volume_cap(Some(per_query));
    let progress = WebProgress {
        observer: observer.as_ref(),
        read: AtomicUsize::new(0),
        failed: AtomicUsize::new(0),
        searched: AtomicUsize::new(0),
        search_stopped: AtomicBool::new(false),
    };
    progress.now("searching for options".to_string());
    let result = web
        .gather_with_observer(&brief.subject, per_query * queries.len(), Some(&progress))
        .await;
    let result = match result {
        Ok(result) => result,
        Err(e) => {
            tracing::warn!(error = %e, "research: the search for options could not start");
            return (Err(RecipeError::NoPages), 0);
        }
    };
    if result.outside_window > 0 {
        progress.count(OUTSIDE_SPAN, result.outside_window);
    }
    if !result.sources.is_empty() {
        return (Ok(result.sources), result.outside_window);
    }
    // The search tool is given the cut-off date too, so a complete search with
    // no hit at all also means that nothing is recent enough.
    let nothing_recent = result.considered_count == 0
        && progress.searched.load(Ordering::Relaxed) == queries.len()
        && !progress.search_stopped.load(Ordering::Relaxed);
    let none = match web.age_window() {
        Some(window) if result.outside_window > 0 || nothing_recent => {
            RecipeError::NothingInWindow {
                since: window.cutoff_date(),
            }
        }
        Some(_) | None => RecipeError::NoPages,
    };
    (Err(none), result.outside_window)
}

/// Turns the gatherer's events into the card's counts and "now" line.
struct WebProgress<'a> {
    observer: &'a dyn SessionObserver,
    read: AtomicUsize,
    failed: AtomicUsize,
    /// Searches that ended.
    searched: AtomicUsize,
    /// A search failed or was not made.
    search_stopped: AtomicBool,
}

impl WebProgress<'_> {
    fn now(&self, text: String) {
        let waiting = false;
        self.send(RecipeEvent::Now { text, waiting });
    }

    fn count(&self, label: &str, count: usize) {
        let label = label.to_string();
        self.send(RecipeEvent::Tally { label, count });
    }

    fn send(&self, event: RecipeEvent) {
        self.observer.on_event(SessionEvent::Recipe(event));
    }
}

impl GatherObserver for WebProgress<'_> {
    fn on_event(&self, event: GatherEvent) {
        match event {
            GatherEvent::SourceCaptured { url, .. } => {
                self.now(format!("reading {}", page_label(&url)));
                self.count(PAGES_READ, self.read.fetch_add(1, Ordering::Relaxed) + 1);
            }
            GatherEvent::FetchFailed { .. } => {
                self.count(
                    PAGES_FAILED,
                    self.failed.fetch_add(1, Ordering::Relaxed) + 1,
                );
            }
            GatherEvent::QuerySearched { .. } => {
                self.searched.fetch_add(1, Ordering::Relaxed);
            }
            GatherEvent::SearchFailed { .. } | GatherEvent::SearchBudgetExhausted { .. } => {
                self.search_stopped.store(true, Ordering::Relaxed);
            }
            GatherEvent::QueriesDecomposed { .. }
            | GatherEvent::SourceExcluded { .. }
            | GatherEvent::SearchReturnedNoHits
            | GatherEvent::SearchRetrying { .. }
            | GatherEvent::WidthSweepSummary { .. }
            | GatherEvent::VaultSufficient { .. }
            | GatherEvent::PhaseStarted { .. }
            | GatherEvent::PhaseTimedOut { .. }
            | GatherEvent::ProviderCallsSummary { .. }
            | GatherEvent::SearchPartiallyFailed { .. }
            | GatherEvent::VaultStoreFailed { .. } => {}
        }
    }
}

/// How a page is called on the card and in notes: by its site.
pub(super) fn page_label(url: &str) -> String {
    Some(site_of(url))
        .filter(|site| !site.is_empty())
        .unwrap_or_else(|| "a page".to_string())
}

/// An option as the model reads it from a page.
#[derive(Deserialize)]
struct Mention {
    name: String,
    quote: String,
}

/// The options every page names. A page that fails is left out and named in
/// `notes`; when all fail, the first error is returned.
async fn extract_all(
    model: &RecipeModel,
    brief: &Brief,
    pages: &[Source],
    notes: &mut Vec<String>,
) -> Result<Vec<(String, Evidence)>, RecipeError> {
    let replies: Vec<_> = futures::stream::iter(pages)
        .map(|page| async move {
            match extract_options(model, brief, page).await {
                // A stopped run must not go on with the pages that are left.
                Err(RecipeError::Cancelled) => Err(RecipeError::Cancelled),
                reply => Ok((page, reply)),
            }
        })
        .buffered(PAGES_AT_ONCE)
        .try_collect()
        .await?;
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut first_error = None;
    for (page, reply) in replies {
        match reply {
            Ok(options) => found.extend(options),
            Err(e) => {
                tracing::warn!(url = page.path_or_url(), error = %e, "research: page skipped");
                skipped.push(page_label(page.path_or_url()));
                first_error.get_or_insert(e);
            }
        }
    }
    if let Some(e) = first_error {
        if skipped.len() == pages.len() {
            return Err(e);
        }
        notes.push(format!(
            "The options on {} of {} pages could not be extracted, so those pages were skipped: \
             {}.",
            skipped.len(),
            pages.len(),
            skipped.join(", ")
        ));
    }
    Ok(found)
}

/// The options `page` recommends. One whose quote or name is not on the page
/// is dropped.
async fn extract_options(
    model: &RecipeModel,
    brief: &Brief,
    page: &Source,
) -> Result<Vec<(String, Evidence)>, RecipeError> {
    let (Some(text), Some(body)) = (fenced_page(page), page.body()) else {
        return Ok(Vec::new());
    };
    let system = format!("You read web pages for a comparison. {REPLY_RULES}");
    let prompt = format!(
        "List the options that the page at the end recommends or ranks for this comparison. \
         Give each specific option once, by its full name as the page writes it, with a short \
         quote copied word for word from the page that names or recommends it. Leave out \
         options the page advises against, options outside the limits, and makers or \
         categories that are not themselves an option.\n\
         Reply with a JSON list of objects, or [] when there is none:\n\
         [{{\"name\": \"the option\", \"quote\": \"the words on the page\"}}]\n\n\
         The comparison:\n{}\n\nThe page:\n{text}",
        described(brief, "The user's own options", &brief.named),
    );
    let waiting_for = format!("finding options on {}", page_label(page.path_or_url()));
    let mentions: Vec<Mention> = model.ask_json(&waiting_for, &system, &prompt).await?;
    Ok(mentions
        .into_iter()
        .filter_map(|mention| {
            let name = clean_name(&mention.name);
            let evidence = Evidence::from_page(page, &name, &mention.quote)?;
            // The quote is part of the page, so this covers both.
            names_in(body, &name).then_some((name, evidence))
        })
        .collect())
}

/// Let the model merge spellings and pick `wanted` options, best first.
async fn pick(
    model: &RecipeModel,
    brief: &Brief,
    tally: &[Candidate],
    wanted: usize,
) -> Result<Vec<Pick>, RecipeError> {
    let system = format!("You pick the options for a comparison. {REPLY_RULES}");
    let candidates: Vec<String> = tally
        .iter()
        .take(LISTED_CANDIDATES)
        .enumerate()
        .map(|(index, candidate)| {
            let quote = candidate.evidence.first().map(Evidence::quote_inline);
            format!(
                "{index}: {} - sites: {} - \"{}\"",
                candidate.name,
                candidate.sites().len(),
                quote.unwrap_or_default()
            )
        })
        .collect();
    let prompt = format!(
        "Pick the {wanted} best options for this comparison from the numbered candidates at \
         the end, best first by what they are ranked by. Each line has the number, the name, \
         how many sites name it and a quote. Pick only candidates that keep to the limits. \
         When several candidates are spellings of one option, give all their numbers in one \
         pick; different models or versions are different options. Give each number once. \
         When candidates are one of the user's own options under another spelling, add a pick \
         with the user's spelling as its name.\n\
         Reply with a JSON list of objects:\n\
         [{{\"name\": \"the option\", \"merged\": [the numbers of its candidates]}}]\n\n\
         The comparison:\n{}\n\nThe candidates:\n{}",
        described(brief, "The user's own options", &brief.named),
        fenced(&candidates.join("\n")),
    );
    model
        .ask_json("picking the options", &system, &prompt)
        .await
}

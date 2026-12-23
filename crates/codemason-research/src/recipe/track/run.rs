//! The tracker run: from the prompt to the files of an edition.
//!
//! `run` goes through the stages of [`track_stages`]. It searches afresh, reads
//! the items the pages report, looks up again the earlier ones it did not find,
//! compares the result with the last snapshot and writes the edition.
//!
//! The snapshot is written last. A run that ends before that leaves the last
//! edition as the newest one, and the next run compares with it.
//!
//! Depends on [`crate::recipe::run`] for what a run is given, and on the other
//! modules of [`crate::recipe::track`] for the work of each stage.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, NaiveTime, Utc};

use super::extract::{Reader, Reading, Unquoted, reading_notes, unquoted_section};
use super::merge::{Merge, merge_titles, merges_section, new_titles, other_wordings};
use super::recheck::{Rechecker, WebClock};
use super::render::{current_sources, items};
use super::search::plan_queries;
use super::setup::{agree_plan, saved_plan};
use super::snapshot::{save_new, save_snapshot_then};
use super::words::{first_facts, pick_facts, same_meaning};
use super::{
    Changes, Edition, Extras, Matched, Newsletter, Recheck, SNAPSHOT_VERSION, Snapshot, compare,
    counts_line, items_to_recheck, match_items, newest_snapshot, next_edition, parse_day,
    render_current, render_update, take_back_changes, update_path,
};
use crate::document::fence_source_body;
use crate::item::ResearchItem;
use crate::manager::ResearchError;
use crate::recipe::depth_plan::{TrackPlan, track_plan};
use crate::recipe::events::RecipeEvent;
use crate::recipe::evidence::Evidence;
use crate::recipe::model::RecipeError;
use crate::recipe::run::{Card, RecipeContext, RecipeDone};
use crate::recipe::setup::RecipePlan;
use crate::recipe::web::{WebLog, WebTotals, corpa_sections, limits_met};
use crate::session::{RunOutcome, SessionPhase};
use crate::source::{Source, canonical_url};

/// The stages of a tracker run, in order. A run that agrees what to watch has
/// one more: see [`track_stages`].
pub const TRACK_STAGES: &[&str] = &["Prepare", "Search", "Items", "Re-check", "Compare", "Write"];

/// The stage in which the user reviews what to watch.
const YOUR_CHECK: &str = "Your check";

/// The [`RecipeEvent::Tally`] label of the different items the pages report.
pub const ITEMS_FOUND: &str = "items found";
/// The [`RecipeEvent::Tally`] label of earlier items looked up again.
pub const RECHECKED: &str = "re-checked";

/// The part of the web time that the search leaves for re-checks.
const RECHECK_SHARE: f64 = 1.0 / 3.0;

/// The stages of a run, in order.
///
/// # Arguments
/// * `with_check` - the run agrees what to watch, which puts "Your check" after
///   "Prepare". That is so for a first run, and for a later one whose
///   `plan.json` is gone.
#[must_use]
pub fn track_stages(with_check: bool) -> Vec<&'static str> {
    let mut stages = TRACK_STAGES.to_vec();
    if with_check {
        stages.insert(1, YOUR_CHECK);
    }
    stages
}

/// Where each stage is on the card.
pub(super) struct TrackStages {
    pub(super) prepare: usize,
    check: Option<usize>,
    search: usize,
    items: usize,
    recheck: usize,
    compare: usize,
    write: usize,
}

impl TrackStages {
    fn new(with_check: bool) -> Self {
        let after = usize::from(with_check);
        Self {
            prepare: 0,
            check: with_check.then_some(1),
            search: 1 + after,
            items: 2 + after,
            recheck: 3 + after,
            compare: 4 + after,
            write: 5 + after,
        }
    }

    pub(super) fn skip_check(&self, card: &Card, why: &str) {
        if let Some(check) = self.check {
            card.skip(check, why);
        }
    }

    pub(super) fn start_check(&self, card: &Card) {
        if let Some(check) = self.check {
            card.start(check);
        }
    }

    pub(super) fn finish_check(&self, card: &Card) {
        if let Some(check) = self.check {
            card.done(check);
        }
    }
}

/// One run of a tracker.
struct Tracker<'a> {
    ctx: &'a RecipeContext<'a>,
    card: Card,
    stages: TrackStages,
    log: WebLog,
    limits: TrackPlan,
    plan: RecipePlan,
    /// The last snapshot; one without items for a first run.
    previous: Snapshot,
    /// The edition of this run.
    edition: Edition,
    first: bool,
}

/// What a run learns on its way, for its files.
#[derive(Default)]
struct Learned {
    /// Plain sentences for the report and the newsletter.
    notes: Vec<String>,
    /// The pages read.
    pages: Vec<Source>,
    /// What no quote backs.
    unquoted: Vec<Unquoted>,
    /// Titles counted as an item with another title.
    merged: Vec<Merge>,
    /// The sites of pages the model could not read.
    skipped: Vec<String>,
}

impl Learned {
    /// Add what was left out of `reading`.
    fn left_out(&mut self, reading: &mut Reading) {
        self.unquoted.append(&mut reading.unquoted);
        for site in reading.skipped.drain(..) {
            if !self.skipped.contains(&site) {
                self.skipped.push(site);
            }
        }
    }
}

/// Run a tracker.
///
/// # Errors
/// As [`run_recipe`](crate::recipe::run::run_recipe) says. No file of the
/// edition is written unless all stages before the last one went through.
pub(crate) async fn run(ctx: &RecipeContext<'_>) -> Result<RunOutcome, ResearchError> {
    let mut learned = Learned::default();
    let tracker = Tracker::prepare(ctx, &mut learned.notes).await?;
    let mut clock = WebClock::new(ctx.config.web.web_phase_timeout_secs);
    learned.pages = tracker.search(&mut clock).await?;
    let mut matched = tracker.read_items(&mut learned).await?;
    let results = tracker
        .recheck(&mut matched, &mut clock, &mut learned)
        .await?;

    ctx.phase(SessionPhase::Synthesize);
    let (snapshot, changes) = tracker
        .compare(matched, results, &mut learned.notes)
        .await?;
    tracker.write(snapshot, &changes, learned).await
}

impl<'a> Tracker<'a> {
    /// Load the last edition, and agree what to watch when that is not settled.
    async fn prepare(
        ctx: &'a RecipeContext<'a>,
        notes: &mut Vec<String>,
    ) -> Result<Self, RecipeError> {
        let card = Card::new(ctx.observer.clone());
        let name = &ctx.item.name;
        // Read before the stages are named, because these depend on both. An
        // error is returned after that, so that it shows on the first one.
        let previous = newest_snapshot(ctx.root(), name).await;
        let saved = saved_plan(ctx, notes).await;
        let first = matches!(previous, Ok(None));
        let with_check = first || matches!(saved, Ok(None));
        let stages = TrackStages::new(with_check);
        card.stages(&track_stages(with_check));
        card.start(stages.prepare);
        let (previous, saved) = (previous?, saved?);
        let edition = next_edition(ctx.root(), name, &crate::io::dated_stamp(ctx.started)).await?;

        ctx.phase(SessionPhase::Web);
        let plan = match saved {
            Some(plan) => {
                card.done(stages.prepare);
                stages.skip_check(&card, "the saved list is used");
                plan
            }
            None => agree_plan(ctx, &card, &stages, previous.as_ref(), notes).await?,
        };
        let mut previous = previous.unwrap_or_else(|| Snapshot {
            version: SNAPSHOT_VERSION,
            edition: edition.clone(),
            topic: String::new(),
            items: Vec::new(),
        });
        // The new files are about the topic of this run.
        previous.topic.clone_from(&ctx.item.topic);
        Ok(Self {
            ctx,
            card,
            stages,
            log: WebLog::new(ctx.observer.clone()),
            limits: track_plan(ctx.depth()),
            plan,
            previous,
            edition,
            first,
        })
    }

    fn reader(&self) -> Reader<'_> {
        Reader {
            model: &self.ctx.model,
            topic: &self.ctx.item.topic,
            plan: &self.plan,
            earlier: &self.previous.items,
        }
    }

    /// Search for new and changed items, and return the pages read.
    ///
    /// # Errors
    /// [`RecipeError::NoPages`] when none could be read. That the time span
    /// left no page is an error for a first run only: for a later one it is a
    /// quiet period.
    async fn search(&self, clock: &mut WebClock) -> Result<Vec<Source>, RecipeError> {
        let ctx = self.ctx;
        self.card.start(self.stages.search);
        let topic = &ctx.item.topic;
        let queries = plan_queries(&ctx.model, topic, &self.plan, self.limits.queries).await?;
        let to_recheck = self.previous.items.iter().any(|item| !item.ended);
        let kept = if to_recheck { RECHECK_SHARE } else { 0.0 };
        let (started, deadline) = (Instant::now(), clock.deadline(kept));
        let per_query = self.limits.pages_per_query;
        let stage = Some(self.stages.search);
        let pass = self
            .log
            .pass_in(stage, &ctx.web, topic, &queries, per_query, deadline);
        let pass = ctx.model.unless_cancelled(pass).await?;
        clock.spend(started);
        if pass.pages.is_empty() {
            let nothing_recent =
                ctx.web.age_window().is_some() && (pass.outside > 0 || pass.no_hits);
            if !nothing_recent {
                return Err(RecipeError::NoPages);
            }
            if self.first {
                return Err(self.no_items());
            }
        }
        self.card.done(self.stages.search);
        Ok(pass.pages)
    }

    /// Read the items on the pages, and tell the earlier ones from the new.
    async fn read_items(&self, learned: &mut Learned) -> Result<Matched, RecipeError> {
        let stage = self.stages.items;
        self.card.start(stage);
        let total = learned.pages.len();
        let progress = |done| self.card.count(stage, done, total);
        let earlier = &self.previous.items;
        let reader = self.reader();
        let mut reading = reader.read_pages(&learned.pages, progress).await?;
        learned.left_out(&mut reading);
        let mut matched = match_items(earlier, reading.found);
        match merge_titles(&self.ctx.model, earlier, &mut matched).await {
            Ok(merged) => {
                learned.merged = merged.among_new;
                if merged.cut {
                    learned.notes.push(
                        "There were too many titles to check all of them for other names of \
                         known items, so an item could be listed twice."
                            .to_string(),
                    );
                }
            }
            Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
            Err(e) => {
                tracing::warn!(error = %e, "research: new titles are not checked for duplicates");
                learned.notes.push(
                    "The model could not check whether new titles are other names of known \
                     items, so an item could be listed twice."
                        .to_string(),
                );
            }
        }
        learned.merged.extend(other_wordings(earlier, &matched));
        let new = new_titles(&matched).len();
        if self.first && new == 0 {
            return Err(self.no_items());
        }
        self.card.tally(ITEMS_FOUND, matched.known.len() + new);
        self.card.done(stage);
        Ok(matched)
    }

    /// Look up again the earlier items that no page reports.
    async fn recheck(
        &self,
        matched: &mut Matched,
        clock: &mut WebClock,
        learned: &mut Learned,
    ) -> Result<BTreeMap<String, Recheck>, RecipeError> {
        let stage = self.stages.recheck;
        if self.first {
            self.card.skip(stage, "this is the first edition");
            return Ok(BTreeMap::new());
        }
        let missing = items_to_recheck(&self.previous, matched, &self.edition);
        if missing.is_empty() {
            self.card.skip(stage, "every earlier item was found");
            return Ok(BTreeMap::new());
        }
        self.card.start(stage);
        let most = self.limits.max_rechecks.min(missing.len());
        let rechecker = Rechecker {
            ctx: self.ctx,
            log: &self.log,
            reader: self.reader(),
            limits: &self.limits,
            pages: &learned.pages,
        };
        let progress = |done, total| self.card.count(stage, done, total);
        let looked_up = rechecker.recheck(&missing[..most], matched, clock, progress);
        let mut looked_up = looked_up.await?;
        self.card.tally(RECHECKED, looked_up.results.len());
        learned.left_out(&mut looked_up.reading);
        learned.pages.extend(looked_up.pages);
        match missing.len() - looked_up.results.len() {
            0 => {}
            1 => learned.notes.push(
                "1 earlier item was not looked up again in full, for lack of time or searches, or \
                 because of the depth's limit. It is first in line next time."
                    .to_string(),
            ),
            n => learned.notes.push(format!(
                "{n} earlier items were not looked up again in full, for lack of time or \
                 searches, or because of the depth's limit. They are first in line next time."
            )),
        }
        self.card.done(stage);
        Ok(looked_up.results)
    }

    /// The snapshot of this edition, and how it differs from the last one.
    async fn compare(
        &self,
        matched: Matched,
        results: BTreeMap<String, Recheck>,
        notes: &mut Vec<String>,
    ) -> Result<(Snapshot, Changes), RecipeError> {
        let stage = self.stages.compare;
        if self.first {
            self.card.skip(stage, "this is the first edition");
        } else {
            self.card.start(stage);
        }
        let edition = self.edition.clone();
        let most = self.limits.max_items;
        let (mut snapshot, mut changes) = compare(&self.previous, matched, results, most, edition);
        if self.first {
            return Ok((snapshot, changes));
        }
        match same_meaning(&self.ctx.model, &changes).await {
            Ok(same) => {
                take_back_changes(&self.previous, &mut snapshot, &mut changes, &same);
            }
            Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
            Err(e) => {
                tracing::warn!(error = %e, "research: changes are not checked for meaning");
                notes.push(
                    "The model could not check whether changed values mean the same, so some \
                     changes can be a difference in wording only."
                        .to_string(),
                );
            }
        }
        self.card.done(stage);
        Ok((snapshot, changes))
    }

    /// The error of a first run that finds nothing to track.
    fn no_items(&self) -> RecipeError {
        let since = self.ctx.web.age_window().map(|window| window.cutoff_date());
        RecipeError::NoItems { since }
    }

    // -- The files --------------------------------------------------------

    /// Write the edition and finish the run: the newsletter, then the report and
    /// its companion, and the snapshot last.
    async fn write(
        &self,
        snapshot: Snapshot,
        changes: &Changes,
        learned: Learned,
    ) -> Result<RunOutcome, ResearchError> {
        let ctx = self.ctx;
        self.card.start(self.stages.write);
        let words = if self.first {
            Newsletter::default()
        } else {
            self.words(changes).await?
        };
        let totals = self.log.totals();
        let notes = self.all_notes(&learned, &totals);
        let window = ctx.web.age_window();
        let item = written_item(ctx, &totals, &snapshot, &learned.pages);
        let extras = Extras {
            notes: &notes,
            cloak: item.url_cloak,
        };
        let body = render_current(&snapshot, window.as_ref(), &extras);
        let mut corpa = corpa_sections(&totals, ctx.searches.used(), item.url_cloak);
        corpa.push_str(&unquoted_section(&learned.unquoted, item.url_cloak));
        corpa.push_str(&merges_section(&learned.merged, item.url_cloak));

        // The last moment at which a stop leaves nothing behind.
        ctx.model.unless_cancelled(async {}).await?;
        ctx.phase(SessionPhase::Assemble);
        let mut newsletter = Unfinished(None);
        if !self.first {
            let (from, to) = (&self.previous.edition, &self.edition);
            let topic = &snapshot.topic;
            let window = window.as_ref();
            let text = render_update(topic, from, to, &words, changes, window, &extras);
            let path = update_path(ctx.root(), &item.name, to);
            let placed = path.clone();
            let placed = move || Unfinished(Some(placed));
            newsletter = save_new(&path, &text, "a newsletter", placed).await?;
        }
        let document = ctx
            .manager
            .write_recipe_document(&item, &body, &corpa)
            .await?;
        // The newsletter stays from the moment the snapshot is there, which is one
        // step even for a run that is stopped. Without a snapshot it goes.
        let keep = move || newsletter.0.take();
        let path = save_snapshot_then(ctx.root(), &item.name, &snapshot, keep).await?;

        self.card.done(self.stages.write);
        self.card.send(RecipeEvent::Now {
            text: String::new(),
            waiting: false,
        });
        let live = snapshot.items.iter().filter(|item| !item.ended).count();
        ctx.finish(RecipeDone {
            document,
            item,
            pages: totals.read.len(),
            excluded: totals.dropped.len(),
            outside: totals.outside.len(),
            headline: if self.first {
                format!("Now tracking {}", items(live))
            } else {
                counts_line(changes)
            },
            open: path
                .as_deref()
                .and_then(Path::file_name)
                .map(|file| file.to_string_lossy().into_owned()),
            file: path,
        })
        .await
    }

    /// The words of the newsletter. The model picks the main news, or code when
    /// that fails.
    async fn words(&self, changes: &Changes) -> Result<Newsletter, RecipeError> {
        let topic = &self.ctx.item.topic;
        let facts = match pick_facts(&self.ctx.model, topic, changes).await {
            Ok(facts) => facts,
            Err(RecipeError::Cancelled) => return Err(RecipeError::Cancelled),
            Err(e) => {
                tracing::warn!(error = %e, "research: code picks the main news");
                first_facts(changes)
            }
        };
        Ok(Newsletter::about(topic, facts))
    }

    /// Every sentence about what the run went without.
    fn all_notes(&self, learned: &Learned, totals: &WebTotals) -> Vec<String> {
        let mut notes = learned.notes.clone();
        notes.extend(limits_met(self.ctx, totals));
        if totals.search_failed {
            notes.push("Some searches failed, so items can be missing.".to_string());
        }
        notes.extend(reading_notes(learned.unquoted.len(), &learned.skipped));
        notes
    }
}

/// The newsletter of an edition that is not finished. It is removed when the
/// run fails or is stopped, unless the path is taken out first.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = &self.0
            && let Err(e) = std::fs::remove_file(path)
        {
            // The next run then takes the next number.
            tracing::warn!(error = %e, "research: an unfinished newsletter stays");
        }
    }
}

/// The item with the searches made and the pages the report cites: source `n` of
/// the report is source `n` of the item.
fn written_item(
    ctx: &RecipeContext<'_>,
    totals: &WebTotals,
    snapshot: &Snapshot,
    pages: &[Source],
) -> ResearchItem {
    let mut item = ctx.item.clone();
    // Each report is dated by its own run, as every type's is: the date leads to
    // the file.
    item.created_at = Utc::now();
    item.modified_at = item.created_at;
    item.sources.clear();
    item.set_queries(totals.searches.clone());
    for cited in current_sources(snapshot) {
        let url = canonical_url(&cited.url);
        let page = pages
            .iter()
            .find(|page| canonical_url(page.path_or_url()) == url);
        let page = page.cloned();
        item.add_source(page.unwrap_or_else(|| recorded_page(snapshot, cited)));
    }
    item
}

/// A page this run did not read, as the snapshot has it: its quotes, so that the
/// numbers of the report still lead to a file.
fn recorded_page(snapshot: &Snapshot, cited: &Evidence) -> Source {
    let url = canonical_url(&cited.url);
    let mut quotes: Vec<&str> = Vec::new();
    let mut read_in = None;
    for item in &snapshot.items {
        let ending = item.ending.iter().map(|ending| &ending.evidence);
        let recorded = item.evidence.iter().chain(item.details.values());
        for evidence in recorded.chain(ending) {
            if canonical_url(&evidence.url) == url {
                if !quotes.contains(&evidence.quote.as_str()) {
                    quotes.push(&evidence.quote);
                }
                read_in = read_in.max(Some(&item.last_confirmed));
            }
        }
    }
    let midnight = |day: &str| -> Option<DateTime<Utc>> {
        Some(parse_day(day)?.and_time(NaiveTime::MIN).and_utc())
    };
    let day = read_in.map(|edition| edition.date.as_str());
    let body = format!(
        "This run did not read the page. An earlier edition recorded these quotes from it:\n\n{}",
        quotes.join("\n")
    );
    Source::Web {
        url: cited.url.clone(),
        title: cited.title.clone(),
        captured_at: day.and_then(midnight).unwrap_or_else(Utc::now),
        published_at: cited.published.as_deref().and_then(midnight),
        body_path: PathBuf::from("sources/web-01.md"),
        body: fence_source_body(&body),
        relevance: String::new(),
        search_tool: String::new(),
        search_engine: String::new(),
        content_type: None,
        page_type: None,
        media_type: "page".to_string(),
        language: None,
        author: None,
        oa_recovery: None,
    }
}

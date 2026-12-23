//! The tracker run: from the prompt to the files of an edition.
//!
//! `run` goes through the stages of [`track_stages`]. It searches afresh, reads
//! the items the pages report, looks up again the earlier ones it did not find,
//! compares the result with the last snapshot and writes the edition.
//!
//! The snapshot is written last. A run that ends before that leaves the last
//! edition as the newest one, and the next run compares with it.
//!
//! A run that turns a finished report into a tracker first makes the report's
//! pages the last edition, and saves that one with its own files.
//!
//! Depends on [`crate::recipe::run`] for what a run is given, and on the other
//! modules of [`crate::recipe::track`] for the work of each stage.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, NaiveTime, Utc};

use super::baseline::{Before, ReportPages, keep_copy, origin, report_pages};
use super::extract::{Reader, Reading, Unquoted, reading_notes, unquoted_section};
use super::merge::{Merge, merge_titles, merges_section, new_titles, other_wordings};
use super::recheck::{Rechecker, WebClock};
use super::render::{current_sources, items};
use super::search::plan_queries;
use super::setup::{agree_plan, saved_plan};
use super::snapshot::{StartedFrom, cited_texts, save_new, save_snapshot_then, sort_sites};
use super::words::{first_facts, pick_facts, same_meaning};
use super::{
    Changes, Edition, Extras, Matched, Newsletter, Recheck, SNAPSHOT_VERSION, Snapshot, compare,
    counts_line, items_to_recheck, match_items, newest_snapshot, next_edition, parse_day,
    render_current, render_update, save_snapshot, snapshot_path, take_back_changes, update_path,
};
use crate::document::{AssembledDocument, fence_source_body};
use crate::io::{ResearchIo, ResearchIoError, dated_research_file_name, dated_stamp};
use crate::item::ResearchItem;
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::depth_plan::{TrackPlan, track_plan};
use crate::recipe::events::RecipeEvent;
use crate::recipe::evidence::Evidence;
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::recipe::run::{Card, RecipeContext, RecipeDone};
use crate::recipe::setup::{PLAN_FILE, RecipePlan};
use crate::recipe::web::{WebLog, WebTotals, corpa_sections, limits_met};
use crate::session::{RunOutcome, SessionPhase};
use crate::source::{Source, canonical_url};
use crate::status::ResearchStatus;

/// The stages of a tracker run, in order. A run that agrees what to watch has
/// one more: see [`track_stages`].
pub const TRACK_STAGES: &[&str] = &["Prepare", "Search", "Items", "Re-check", "Compare", "Write"];

/// The stage in which the user reviews what to watch.
const YOUR_CHECK: &str = "Your check";

/// The stage that reads the items of the report a tracker is made from.
const REPORT_PAGES: &str = "Report pages";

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

/// [`track_stages`], and "Report pages" before "Search" when the run reads the
/// items of a report (`from_report`).
fn stage_labels(with_check: bool, from_report: bool) -> Vec<&'static str> {
    let mut stages = track_stages(with_check);
    if from_report {
        stages.insert(1 + usize::from(with_check), REPORT_PAGES);
    }
    stages
}

/// Where each stage is on the card.
pub(super) struct TrackStages {
    pub(super) prepare: usize,
    check: Option<usize>,
    report: Option<usize>,
    search: usize,
    items: usize,
    recheck: usize,
    compare: usize,
    write: usize,
}

impl TrackStages {
    fn new(with_check: bool, from_report: bool) -> Self {
        let checked = usize::from(with_check);
        let after = checked + usize::from(from_report);
        Self {
            prepare: 0,
            check: with_check.then_some(1),
            report: from_report.then_some(1 + checked),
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
    /// The report's pages, when this run reads the last snapshot from them.
    /// That snapshot is then not saved yet.
    from_report: ReportPages,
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
    let mut tracker = Tracker::prepare(ctx, &mut learned.notes).await?;
    tracker.read_report(&mut learned).await?;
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
        let new = matches!(previous, Ok(None));
        // With a snapshot there, a run that made one from the report was killed
        // before it finished. This one goes on from it.
        let report = ctx.report.as_ref().filter(|_| new);
        let with_check = new || matches!(saved, Ok(None));
        let stages = TrackStages::new(with_check, report.is_some());
        card.stages(&stage_labels(with_check, report.is_some()));
        card.start(stages.prepare);
        let (previous, mut saved) = (previous?, saved?);
        if report.is_some() && !ctx.config.recipe.properties.is_empty() {
            // Agreed for a conversion that did not finish. This one names what to
            // watch itself.
            saved = None;
        }
        let mut date = dated_stamp(ctx.started);
        let mut from_report = ReportPages::default();
        if report.is_some() {
            from_report = report_pages(ctx.root(), name).await?;
        }
        if let Some(report) = &ctx.report {
            // Also when the clock went back since the report.
            date = date.max(report.date.clone());
        }
        let mut edition = next_edition(ctx.root(), name, &date).await?;
        // The report has the first edition of its day, which is not on disk yet.
        if report.is_some_and(|report| edition == report.edition()) {
            edition.run += 1;
        }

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
            started_from: None,
            items: Vec::new(),
            site_types: BTreeMap::new(),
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
            first: new && report.is_none(),
            from_report,
        })
    }

    /// Make the report that this run starts from the last edition, from the
    /// pages it has saved. Nothing for any other run.
    ///
    /// Neither the depth's limit on new items nor `--age` applies: an item left
    /// out here would be reported as added.
    ///
    /// # Errors
    /// [`RecipeError::NoReportItems`] when the pages report none, and those of
    /// reading them.
    async fn read_report(&mut self, learned: &mut Learned) -> Result<(), RecipeError> {
        let ctx = self.ctx;
        let (Some(stage), Some(report)) = (self.stages.report, &ctx.report) else {
            return Ok(());
        };
        self.card.start(stage);
        let matched = self
            .find_items(&self.from_report.pages, stage, learned)
            .await?;
        if new_titles(&matched).is_empty() {
            // Agreed for a tracker that this item cannot become.
            let plan = ResearchIo::item_dir(ctx.root(), &ctx.item.name).join(PLAN_FILE);
            if let Err(e) = tokio::fs::remove_file(&plan).await {
                tracing::warn!(error = %e, "research: the plan of a refused tracker stays");
            }
            return Err(RecipeError::NoReportItems);
        }
        self.previous.edition = report.edition();
        self.previous.started_from = Some(report.started_from(self.from_report.saved_texts));
        let no_checks = BTreeMap::new();
        let edition = report.edition();
        let (first, _) = compare(&self.previous, matched, no_checks, usize::MAX, edition);
        self.previous = first;
        self.card.done(stage);
        Ok(())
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
        let pages = std::mem::take(&mut learned.pages);
        let matched = self.find_items(&pages, stage, learned).await;
        learned.pages = pages;
        let matched = matched?;
        let new = new_titles(&matched).len();
        if self.first && new == 0 {
            return Err(self.no_items());
        }
        self.card.tally(ITEMS_FOUND, matched.known.len() + new);
        self.card.done(stage);
        Ok(matched)
    }

    /// The items on `pages`, matched with the earlier ones and with each other.
    /// The progress is counted on `stage`.
    async fn find_items(
        &self,
        pages: &[Source],
        stage: usize,
        learned: &mut Learned,
    ) -> Result<Matched, RecipeError> {
        let progress = |done| self.card.count(stage, done, pages.len());
        let earlier = &self.previous.items;
        let mut reading = self.reader().read_pages(pages, progress).await?;
        learned.left_out(&mut reading);
        let mut matched = match_items(earlier, reading.found);
        match merge_titles(&self.ctx.model, earlier, &mut matched).await {
            Ok(merged) => {
                learned.merged.extend(merged.among_new);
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

    /// Write the edition and finish the run.
    async fn write(
        &self,
        mut snapshot: Snapshot,
        changes: &Changes,
        mut learned: Learned,
    ) -> Result<RunOutcome, ResearchError> {
        let ctx = self.ctx;
        self.card.start(self.stages.write);
        let words = if self.first {
            Newsletter::default()
        } else {
            self.words(changes).await?
        };
        let unsorted = sort_sites(&ctx.model, &mut snapshot, changes).await?;
        learned.notes.extend(unsorted);
        let totals = self.log.totals();
        let notes = self.all_notes(&learned, &totals);
        let window = ctx.web.age_window();
        let pages = learned.pages.iter().chain(&self.from_report.pages);
        let texts = cited_texts(&snapshot, pages.clone()).await;
        let item = written_item(ctx, &totals, &snapshot, pages);

        // A report that this run writes over is copied first, and the editions
        // refer to the copy.
        let mut previous = self.previous.clone();
        let target = dated_research_file_name(&dated_stamp(item.created_at));
        let report = ctx.report.as_ref();
        let copy = report.and_then(|report| report.copy_name(&target));
        if let (Some(report), Some(copy)) = (report, &copy) {
            let refer = |from: &mut StartedFrom| {
                if from.file == report.file {
                    from.file.clone_from(copy);
                }
            };
            previous.started_from.iter_mut().for_each(refer);
            snapshot.started_from.iter_mut().for_each(refer);
        }
        let from = snapshot.started_from.as_ref();
        let copied = copy.as_deref();
        let origin =
            from.map(|from| origin(ctx.root(), &item.name, from, &previous.edition, copied));

        let extras = Extras {
            notes: &notes,
            cloak: item.url_cloak,
            origin: origin.as_ref(),
            site_types: Some(&snapshot.site_types),
            texts: Some(&texts),
        };
        let body = render_current(&snapshot, window.as_ref(), &extras);
        let mut corpa = corpa_sections(&totals, ctx.searches.used(), item.url_cloak);
        corpa.push_str(&unquoted_section(&learned.unquoted, item.url_cloak));
        corpa.push_str(&merges_section(&learned.merged, item.url_cloak));
        let newsletter = (!self.first).then(|| {
            let (from, to) = (&previous.edition, &self.edition);
            let (topic, window) = (&snapshot.topic, window.as_ref());
            render_update(topic, from, to, &words, changes, window, &extras)
        });

        // The last moment at which a stop leaves nothing behind.
        ctx.model.unless_cancelled(async {}).await?;
        ctx.phase(SessionPhase::Assemble);
        let live = snapshot.items.iter().filter(|item| !item.ended).count();
        let files = EditionFiles {
            manager: ctx.manager.clone(),
            model: ctx.model.clone(),
            item: item.clone(),
            body,
            corpa,
            newsletter,
            snapshot,
        };
        let (document, path) = match report {
            None => files.write().await?,
            Some(report) => {
                let conversion = Conversion {
                    first: (!self.from_report.pages.is_empty()).then_some(previous),
                    copy: copy.map(|copy| (report.file.clone(), copy)),
                };
                conversion.write(files).await?
            }
        };

        self.card.done(self.stages.write);
        self.card.send(RecipeEvent::Now {
            text: String::new(),
            waiting: false,
        });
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

/// The files of an edition, ready to be written.
struct EditionFiles {
    manager: ResearchManager,
    /// Tells whether the run is stopped.
    model: RecipeModel,
    item: ResearchItem,
    /// The current view.
    body: String,
    corpa: String,
    /// `None` for a first edition.
    newsletter: Option<String>,
    snapshot: Snapshot,
}

impl EditionFiles {
    /// Write the newsletter, then the report and its companion, and the snapshot
    /// last. Returns the report and where the newsletter is.
    async fn write(&self) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        let (root, name) = (self.manager.root(), &self.item.name);
        let mut newsletter = Unfinished(None);
        if let Some(text) = &self.newsletter {
            let path = update_path(root, name, &self.snapshot.edition);
            let placed = path.clone();
            let placed = move || Unfinished(Some(placed));
            newsletter = save_new(&path, text, "a newsletter", placed).await?;
        }
        let document = self
            .manager
            .write_recipe_document(
                &self.item,
                &self.body,
                &self.corpa,
                &self.snapshot.site_types,
            )
            .await?;
        self.model.unless_cancelled(async {}).await?;
        // The newsletter stays from the moment the snapshot is there, which is one
        // step even for a run that is stopped. Without a snapshot it goes.
        let keep = move || newsletter.0.take();
        let path = save_snapshot_then(root, name, &self.snapshot, keep).await?;
        Ok((document, path))
    }
}

/// What a run writes besides its edition when it makes a tracker of a report.
struct Conversion {
    /// The edition that the report becomes, unless it is saved already.
    first: Option<Snapshot>,
    /// The report's file and the name of its copy, when it is written over.
    copy: Option<(String, String)>,
}

impl Conversion {
    /// Write the copy, the report's edition and then `files`. When that fails or
    /// the run is stopped, every file is put back: the item is a report until
    /// the new edition is finished.
    ///
    /// A stop drops the caller at once, so the work is done in a task of its
    /// own. That holds the item's write lock, and the session waits for it
    /// before it ends a stopped run.
    async fn write(
        self,
        mut files: EditionFiles,
    ) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        // Written as finished: a run stopped at the very end has nobody left to
        // mark the tracker as complete.
        files.item.status = ResearchStatus::Complete;
        let lock = files.manager.item_write_lock(&files.item.name);
        let lock = lock.lock_owned().await;
        let task = tokio::spawn(async move {
            let _lock = lock;
            let (root, name) = (files.manager.root(), &files.item.name);
            let first = self.first.as_ref();
            let first_path = first.map(|first| snapshot_path(root, name, &first.edition));
            let folder = ResearchIo::item_dir(root, name);
            let copy_path = self.copy.as_ref().map(|(_, copy)| folder.join(copy));
            let new: Vec<PathBuf> = copy_path.into_iter().chain(first_path).collect();
            let before = Before::read(root, &files.item, &new).await?;
            let written = self.write_all(&files).await;
            if written.is_err() {
                before.restore().await;
                if let Err(e) = files.manager.refresh_index_entry(name).await {
                    tracing::warn!(error = %e, "research: the index is not up to date");
                }
            }
            written
        });
        task.await
            .unwrap_or_else(|e| Err(ResearchError::from(ResearchIoError::Io(e.into())).into()))
    }

    async fn write_all(
        &self,
        files: &EditionFiles,
    ) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        let (root, name) = (files.manager.root(), &files.item.name);
        if let Some((report, copy)) = &self.copy {
            keep_copy(root, name, report, copy).await?;
        }
        if let Some(first) = &self.first {
            save_snapshot(root, name, first).await?;
        }
        files.write().await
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
fn written_item<'a>(
    ctx: &RecipeContext<'_>,
    totals: &WebTotals,
    snapshot: &Snapshot,
    pages: impl Iterator<Item = &'a Source> + Clone,
) -> ResearchItem {
    let mut item = ctx.item.clone();
    // Each report is dated by its own run, as every type's is: the date leads to
    // the file.
    item.created_at = Utc::now();
    item.modified_at = item.created_at;
    // Not before the report it replaces, which would stay the newest one.
    let report_day = ctx
        .report
        .as_ref()
        .and_then(|report| midnight(&report.date));
    item.created_at = item.created_at.max(report_day.unwrap_or(item.created_at));
    item.sources.clear();
    item.set_queries(totals.searches.clone());
    for cited in current_sources(snapshot) {
        let url = canonical_url(&cited.url);
        let page = pages
            .clone()
            .find(|page| canonical_url(page.path_or_url()) == url);
        let page = page.cloned();
        item.add_source(page.unwrap_or_else(|| recorded_page(snapshot, cited)));
    }
    item
}

/// The start of `day`.
fn midnight(day: &str) -> Option<DateTime<Utc>> {
    Some(parse_day(day)?.and_time(NaiveTime::MIN).and_utc())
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

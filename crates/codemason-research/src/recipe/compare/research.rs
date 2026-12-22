//! Filling the cells: the searches for each option, the reading of the pages,
//! and the second look for what is still empty.
//!
//! The web work of all options comes first and the model reads after it, so a
//! slow model does not cost the last options their searches. The queries come
//! from code, so an option is searched for by the name on the settled list.
//!
//! Depends on [`super::cells`] for the values and [`super::web`] for the
//! passes.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use futures::{StreamExt, TryStreamExt, stream};

use super::cells::{Cell, CellState, extract_page, is_named_on, settle};
use super::discover::page_label;
use super::run::{FILL_GAPS, RESEARCH};
use super::web::{Pass, WebLog};
use crate::extract::EXTRACT_CONCURRENCY;
use crate::recipe::depth_plan::{ComparePlan, GAP_PAGES_PER_ALTERNATIVE};
use crate::recipe::events::{RecipeEvent, StageState};
use crate::recipe::evidence::Evidence;
use crate::recipe::model::RecipeError;
use crate::recipe::run::{Card, RecipeContext};
use crate::recipe::setup::{Property, RecipePlan};
use crate::source::{Source, canonical_url};

/// The [`RecipeEvent::Tally`] label of filled cells.
const CELLS_FILLED: &str = "cells filled";
/// The [`RecipeEvent::Tally`] label of cells whose pages disagree.
const CONFLICTS: &str = "conflicts";

/// The cells of all options, and what they were read from.
pub(super) struct Researched {
    /// `cells[alternative][property]`.
    pub(super) cells: Vec<Vec<Cell>>,
    /// Every page read, each once.
    pub(super) pages: Vec<Source>,
    /// Plain sentences for the report.
    pub(super) notes: Vec<String>,
}

/// What is known of one option while its cells are filled.
struct OptionState {
    /// The evidence for each property of the plan.
    values: Vec<Vec<Evidence>>,
    /// The pages read for it, by [`canonical_url`].
    read: HashSet<String>,
    /// Its searches failed.
    failed: bool,
}

impl OptionState {
    fn empty(&self) -> Vec<usize> {
        let empty = self.values.iter().enumerate();
        empty
            .filter(|(_, found)| found.is_empty())
            .map(|(at, _)| at)
            .collect()
    }

    fn filled(&self) -> usize {
        self.values.iter().filter(|found| !found.is_empty()).count()
    }
}

/// How the reading of pages by the model went, over all options.
#[derive(Default)]
struct Readings {
    asked: usize,
    failed: usize,
    first_error: Option<RecipeError>,
    /// The sites of the pages that could not be read.
    skipped: BTreeSet<String>,
}

/// The work on the cells of one comparison.
pub(super) struct Researcher<'a> {
    ctx: &'a RecipeContext<'a>,
    log: &'a WebLog,
    plan: &'a RecipePlan,
    limits: ComparePlan,
    /// When the run's web time is over.
    deadline: Option<Instant>,
    card: Card,
    names: Vec<String>,
    /// Filled cells for each option.
    filled: Mutex<Vec<usize>>,
    readings: Mutex<Readings>,
}

impl<'a> Researcher<'a> {
    pub(super) fn new(
        ctx: &'a RecipeContext<'a>,
        log: &'a WebLog,
        plan: &'a RecipePlan,
        limits: ComparePlan,
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            ctx,
            log,
            plan,
            limits,
            deadline,
            card: Card::new(ctx.observer.clone()),
            names: plan.alternatives.iter().map(|a| a.name.clone()).collect(),
            filled: Mutex::new(vec![0; plan.alternatives.len()]),
            readings: Mutex::default(),
        }
    }

    /// Fill the cells of every option, in the stages Research and Fill gaps.
    ///
    /// An option whose searches fail keeps what other pages say of it, and the
    /// run goes on.
    ///
    /// # Arguments
    /// * `discovered` - the pages read to find the options. They are used for
    ///   every option they name.
    ///
    /// # Errors
    /// [`RecipeError::Cancelled`] when the run is stopped,
    /// [`RecipeError::NoPages`] when searches or pages failed and not one page
    /// was read, and the first error when the model could read none.
    pub(super) async fn run(&self, discovered: Vec<Source>) -> Result<Researched, RecipeError> {
        let options = self.names.len();
        self.card.count(RESEARCH, 0, options);
        for at in 0..options {
            self.row(at, StageState::Waiting, "", 0);
        }
        let passes: Vec<Pass> = stream::iter(0..options)
            .map(|at| self.search(at))
            .buffered(EXTRACT_CONCURRENCY)
            .try_collect()
            .await?;
        let mut notes = self.failed_searches(&passes);
        let mut pages = discovered;
        let mut work = Vec::new();
        for (name, pass) in self.names.iter().zip(&passes) {
            let known = pages.iter().chain(&pass.pages);
            work.push((self.about(name, known, &HashSet::new()), pass.failed));
        }
        pages.extend(passes.iter().flat_map(|pass| pass.pages.clone()));
        self.check_pages(&pages)?;

        let mut finished = 0;
        let mut states = Vec::new();
        let mut reading = stream::iter(work.into_iter().enumerate())
            .map(|(at, (pages, failed))| self.read_first(at, pages, failed))
            .buffered(EXTRACT_CONCURRENCY);
        while let Some(state) = reading.next().await {
            states.push(state?);
            finished += 1;
            self.card.count(RESEARCH, finished, options);
        }
        drop(reading);
        self.check_readings()?;
        self.count_conflicts(&states);
        self.card.send(RecipeEvent::Stage {
            index: RESEARCH,
            state: StageState::Done,
            done: options,
            total: options,
            note: String::new(),
        });

        let (states, more) = self.fill_gaps(states).await?;
        pages.extend(more);
        self.count_conflicts(&states);
        notes.extend(self.skipped_pages());
        let mut seen = HashSet::new();
        pages.retain(|page| seen.insert(page.path_or_url().to_string()));
        let cells = states
            .into_iter()
            .map(|state| state.values.into_iter().map(settle).collect())
            .collect();
        Ok(Researched {
            cells,
            pages,
            notes,
        })
    }

    /// Search for option `at` and read what is found.
    async fn search(&self, at: usize) -> Result<Pass, RecipeError> {
        self.row(at, StageState::Running, "searching", 0);
        let queries = self.queries(at);
        let pass = self.pass(at, &queries, self.limits.pages_per_query).await?;
        self.row(
            at,
            StageState::Running,
            "waiting to be read",
            pass.pages.len(),
        );
        Ok(pass)
    }

    /// The first searches for option `at`.
    fn queries(&self, at: usize) -> Vec<String> {
        let limit = self.limits.queries_per_alternative;
        option_queries(&self.names[at], self.plan, limit)
    }

    async fn pass(
        &self,
        at: usize,
        queries: &[String],
        per_query: usize,
    ) -> Result<Pass, RecipeError> {
        let about = format!("{} {}", self.names[at], self.plan.item_kind);
        let pass = self
            .log
            .pass(&self.ctx.web, &about, queries, per_query, self.deadline);
        self.ctx.model.unless_cancelled(pass).await
    }

    /// Those of `pages` that name `option`, each once, without the ones in
    /// `read`.
    fn about<'p>(
        &self,
        option: &str,
        pages: impl Iterator<Item = &'p Source>,
        read: &HashSet<String>,
    ) -> Vec<Source> {
        let mut seen = read.clone();
        pages
            .filter(|page| is_named_on(page, option))
            .filter(|page| seen.insert(canonical_url(page.path_or_url())))
            .cloned()
            .collect()
    }

    /// Read `pages` for option `at`, and close its row.
    async fn read_first(
        &self,
        at: usize,
        pages: Vec<Source>,
        failed: bool,
    ) -> Result<OptionState, RecipeError> {
        let mut state = OptionState {
            values: vec![Vec::new(); self.plan.properties.len()],
            read: HashSet::new(),
            failed,
        };
        let all: Vec<usize> = (0..self.plan.properties.len()).collect();
        self.read(at, &mut state, &pages, &all).await?;
        self.close_row(at, &state);
        Ok(state)
    }

    /// Read `pages` for the properties `wanted` of option `at`. A page the
    /// model cannot read is left out.
    async fn read(
        &self,
        at: usize,
        state: &mut OptionState,
        pages: &[Source],
        wanted: &[usize],
    ) -> Result<(), RecipeError> {
        let properties: Vec<Property> = wanted
            .iter()
            .map(|property| self.plan.properties[*property].clone())
            .collect();
        for page in pages {
            self.row(at, StageState::Running, "reading", state.read.len());
            state.read.insert(canonical_url(page.path_or_url()));
            let found = extract_page(
                &self.ctx.model,
                &self.names[at],
                &self.names,
                &properties,
                page,
            );
            let found = found.await;
            let mut readings = self.readings.lock().unwrap_or_else(PoisonError::into_inner);
            readings.asked += 1;
            match found {
                Ok(found) => {
                    for (property, found) in wanted.iter().zip(found) {
                        state.values[*property].extend(found);
                    }
                }
                Err(e @ (RecipeError::Cancelled | RecipeError::NoModel)) => return Err(e),
                Err(e) => {
                    let url = page.path_or_url();
                    tracing::warn!(url, error = %e, "research: page skipped");
                    readings.failed += 1;
                    readings.skipped.insert(page_label(url));
                    readings.first_error.get_or_insert(e);
                }
            }
            drop(readings);
            self.count_filled(at, state.filled());
        }
        Ok(())
    }

    /// Search again for the properties without a value, and read what is new.
    /// Returns the pages found as well.
    async fn fill_gaps(
        &self,
        mut states: Vec<OptionState>,
    ) -> Result<(Vec<OptionState>, Vec<Source>), RecipeError> {
        let has_gaps = |state: &OptionState| !state.failed && !state.empty().is_empty();
        // Asked last, after there is known to be a gap.
        let time_is_over = || self.log.time_is_over(self.deadline);
        let skip = if self.limits.gap_rounds == 0 {
            Some("not at this depth")
        } else if !states.iter().any(has_gaps) {
            Some("nothing to look for again")
        } else if time_is_over() {
            Some("the web time was over")
        } else {
            None
        };
        if let Some(why) = skip {
            self.card.skip(FILL_GAPS, why);
            return Ok((states, Vec::new()));
        }
        let mut pages = Vec::new();
        for round in 0..self.limits.gap_rounds {
            let open = states.iter().filter(|state| has_gaps(state)).count();
            if open == 0 || time_is_over() {
                break;
            }
            self.card.count(FILL_GAPS, 0, open);
            let mut finished = 0;
            let mut next = Vec::new();
            let mut filling = stream::iter(states.into_iter().enumerate())
                .map(|(at, state)| async move {
                    if has_gaps(&state) {
                        self.fill_option(at, state, round).await
                    } else {
                        Ok((state, None))
                    }
                })
                .buffered(EXTRACT_CONCURRENCY);
            while let Some(filled) = filling.next().await {
                let (state, found) = filled?;
                next.push(state);
                if let Some(found) = found {
                    pages.extend(found);
                    finished += 1;
                    self.card.count(FILL_GAPS, finished, open);
                }
            }
            drop(filling);
            states = next;
        }
        self.card.done(FILL_GAPS);
        Ok((states, pages))
    }

    /// One more search for what option `at` still lacks.
    async fn fill_option(
        &self,
        at: usize,
        mut state: OptionState,
        round: usize,
    ) -> Result<(OptionState, Option<Vec<Source>>), RecipeError> {
        let empty = state.empty();
        self.row_of(at, StageState::Running, "searching again", &state);
        let query = gap_query(&self.names[at], self.plan, &empty, round, &self.queries(at));
        let pass = self.pass(at, &[query], GAP_PAGES_PER_ALTERNATIVE).await?;
        let pages = self.about(&self.names[at], pass.pages.iter(), &state.read);
        self.read(at, &mut state, &pages, &empty).await?;
        self.close_row(at, &state);
        Ok((state, Some(pass.pages)))
    }

    /// Stop when no page was read and something failed. Pages that `--age`
    /// left out, and a limit that was reached, are no failure.
    fn check_pages(&self, pages: &[Source]) -> Result<(), RecipeError> {
        let totals = self.log.totals();
        let failed = totals.search_failed || !totals.failed.is_empty();
        let explained = totals.out_of_time || !totals.outside.is_empty();
        if pages.is_empty() && failed && !explained {
            return Err(RecipeError::NoPages);
        }
        Ok(())
    }

    /// Stop when the model could read none of the pages.
    fn check_readings(&self) -> Result<(), RecipeError> {
        let mut readings = self.readings.lock().unwrap_or_else(PoisonError::into_inner);
        if readings.failed < readings.asked {
            return Ok(());
        }
        readings.first_error.take().map_or(Ok(()), Err)
    }

    fn failed_searches(&self, passes: &[Pass]) -> Vec<String> {
        let failed = self.names.iter().zip(passes).filter(|(_, p)| p.failed);
        failed
            .map(|(name, _)| {
                format!("The searches for {name} failed, so little or nothing was found for it.")
            })
            .collect()
    }

    fn skipped_pages(&self) -> Option<String> {
        let readings = self.readings.lock().unwrap_or_else(PoisonError::into_inner);
        let sites: Vec<&str> = readings.skipped.iter().map(String::as_str).collect();
        (!sites.is_empty()).then(|| {
            format!(
                "The model could not read the values on some pages, so those pages were skipped: \
                 {}.",
                sites.join(", ")
            )
        })
    }

    /// Set the filled cells of option `at`, and show the total when it rises.
    fn count_filled(&self, at: usize, count: usize) {
        let mut filled = self.filled.lock().unwrap_or_else(PoisonError::into_inner);
        if filled[at] != count {
            filled[at] = count;
            // Sent under the lock, so that the total never falls.
            self.card.tally(CELLS_FILLED, filled.iter().sum());
        }
    }

    fn count_conflicts(&self, states: &[OptionState]) {
        let values = states.iter().flat_map(|state| &state.values);
        let conflicts = values
            .filter(|found| settle(found.to_vec()).state == CellState::Conflict)
            .count();
        if conflicts > 0 {
            self.card.tally(CONFLICTS, conflicts);
        }
    }

    fn close_row(&self, at: usize, state: &OptionState) {
        if state.failed {
            self.row_of(at, StageState::Failed, "its searches failed", state);
        } else {
            self.row_of(at, StageState::Done, "", state);
        }
    }

    fn row_of(&self, at: usize, state: StageState, note: &str, option: &OptionState) {
        self.row(at, state, note, option.read.len());
    }

    fn row(&self, at: usize, state: StageState, note: &str, pages: usize) {
        let filled = self.filled.lock().unwrap_or_else(PoisonError::into_inner);
        let done = filled[at];
        drop(filled);
        self.card.send(RecipeEvent::Row {
            id: format!("option-{at}"),
            label: self.names[at].clone(),
            state,
            note: note.to_string(),
            pages,
            done,
            total: self.plan.properties.len(),
        });
    }
}

/// The searches for option `name`: one for it as a whole, then one for each
/// group of properties, `limit` in all.
fn option_queries(name: &str, plan: &RecipePlan, limit: usize) -> Vec<String> {
    let mut queries = vec![query(&[name, &plan.item_kind])];
    let groups = limit.saturating_sub(1);
    if groups > 0 && !plan.properties.is_empty() {
        for group in plan
            .properties
            .chunks(plan.properties.len().div_ceil(groups))
        {
            let names: Vec<&str> = group.iter().map(|p| p.name.as_str()).collect();
            queries.push(query(&[name, &names.join(" "), &plan.item_kind]));
        }
    }
    queries
}

/// The search for the properties `empty` of option `name`: for all of them in
/// the first round, then for one at a time with what to look for. The first is
/// for one too when all of them together are a search in `made`, which would
/// only give the same pages.
fn gap_query(
    name: &str,
    plan: &RecipePlan,
    empty: &[usize],
    round: usize,
    made: &[String],
) -> String {
    let empty: Vec<&Property> = empty
        .iter()
        .filter_map(|at| plan.properties.get(*at))
        .collect();
    let names: Vec<&str> = empty.iter().map(|p| p.name.as_str()).collect();
    let all = query(&[name, &names.join(" "), &plan.item_kind]);
    if round == 0 && !made.contains(&all) {
        return all;
    }
    match empty.get(round % empty.len().max(1)) {
        Some(one) => query(&[name, &one.name, &one.look_for, &plan.item_kind]),
        None => all,
    }
}

/// `parts` as one search. Names are cleaned for a table cell, and the escape
/// of a pipe means nothing to a search engine.
fn query(parts: &[&str]) -> String {
    let text = parts.join(" ").replace("\\|", " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

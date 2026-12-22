//! The comparison run: from the prompt to the files.
//!
//! `run` goes through [`COMPARE_STAGES`]. The first three settle the list of
//! options and properties and save it as `plan.json`; an item that has one
//! starts from it. The rest fill the table, score it and write the report.
//!
//! Depends on [`crate::recipe::run`] for what a run is given, and on the other
//! modules of [`crate::recipe::compare`] for the work of each stage.

use std::collections::HashSet;
use std::time::Instant;

use futures::{StreamExt, stream};

use super::discover::{discover_in, needs_search, within_limits};
use super::files::{comparison_path, save_comparison};
use super::render::{render_cloaked_report, render_report};
use super::research::{Researched, Researcher};
use super::score::{COMPARISON_VERSION, Comparison, Verdict, score_cells, standing, write_verdict};
use super::understand::{Brief, propose_properties, understand};
use super::web::{WebLog, WebTotals};
use super::{Cell, name_key, resolve_conflicts};
use crate::extract::EXTRACT_CONCURRENCY;
use crate::io::{ResearchIo, cloak_url};
use crate::item::ResearchItem;
use crate::manager::ResearchError;
use crate::recipe::depth_plan::{ComparePlan, MAX_ALTERNATIVES, compare_plan};
use crate::recipe::events::RecipeEvent;
use crate::recipe::evidence::clean_text;
use crate::recipe::kind::ResearchKind;
use crate::recipe::model::RecipeError;
use crate::recipe::run::{Card, RecipeContext, RecipeDone};
use crate::recipe::setup::{
    Alternative, PLAN_FILE, RecipePlan, ReviewDecision, load_plan, save_plan,
};
use crate::session::{RunOutcome, SessionEvent, SessionPhase, web_phase_deadline};
use crate::source::Source;

/// The stages of a comparison, in order.
pub const COMPARE_STAGES: &[&str] = &[
    "Understand",
    "Find options",
    "Your check",
    "Research",
    "Fill gaps",
    "Score",
    "Write",
];

const UNDERSTAND: usize = 0;
const FIND_OPTIONS: usize = 1;
const YOUR_CHECK: usize = 2;
pub(super) const RESEARCH: usize = 3;
pub(super) const FILL_GAPS: usize = 4;
const SCORE: usize = 5;
const WRITE: usize = 6;

/// The settled list, and what was learned on the way to it.
struct Listed {
    plan: RecipePlan,
    /// Options taken off in the review.
    excluded: Vec<Alternative>,
    /// The pages read to find the options.
    pages: Vec<Source>,
    /// Plain sentences for the report.
    notes: Vec<String>,
    /// When the run's web time is over.
    deadline: Option<Instant>,
}

/// Run a comparison.
///
/// # Errors
/// As [`run_recipe`](crate::recipe::run::run_recipe) says. Nothing of the
/// report is written unless all stages before it went through.
pub(crate) async fn run(ctx: &RecipeContext<'_>) -> Result<RunOutcome, ResearchError> {
    let card = Card::new(ctx.observer.clone());
    card.stages(COMPARE_STAGES);
    let log = WebLog::new(ctx.observer.clone());
    let limits = compare_plan(ctx.depth());

    phase(ctx, SessionPhase::Web);
    let listed = settle_list(ctx, &card, &log, &limits).await?;
    let researcher = Researcher::new(ctx, &log, &listed.plan, limits, listed.deadline);
    let researched = researcher.run(listed.pages.clone()).await?;

    phase(ctx, SessionPhase::Synthesize);
    let pages = researched.pages.clone();
    let comparison = score(ctx, &card, &log, listed, researched).await?;

    phase(ctx, SessionPhase::Assemble);
    write(ctx, &card, &log.totals(), &comparison, &pages).await
}

fn phase(ctx: &RecipeContext<'_>, phase: SessionPhase) {
    ctx.observer.on_event(SessionEvent::Phase { phase });
}

// -- The list -------------------------------------------------------------

/// The saved list of the item, or a new one, which is then saved.
async fn settle_list(
    ctx: &RecipeContext<'_>,
    card: &Card,
    log: &WebLog,
    limits: &ComparePlan,
) -> Result<Listed, RecipeError> {
    let name = &ctx.item.name;
    if let Some(plan) = load_plan(ctx.root(), name).await? {
        let file = format!("{name}/{PLAN_FILE}");
        if plan.kind != ResearchKind::Compare {
            return Err(RecipeError::Plan {
                file,
                reason: format!("it is for a `{}` run", plan.kind.as_str()),
            });
        }
        let mut notes = Vec::new();
        let plan = usable(plan, &file, &mut notes)?;
        for stage in [UNDERSTAND, FIND_OPTIONS, YOUR_CHECK] {
            card.skip(stage, "the saved list is used");
        }
        return Ok(Listed {
            plan,
            excluded: Vec::new(),
            pages: Vec::new(),
            notes,
            deadline: web_phase_deadline(ctx.config),
        });
    }
    let mut listed = propose_list(ctx, card, log, limits).await?;
    review(ctx, card, &mut listed).await?;
    save_plan(ctx.root(), name, &listed.plan).await?;
    Ok(listed)
}

/// Read the prompt and find the options it asks for.
async fn propose_list(
    ctx: &RecipeContext<'_>,
    card: &Card,
    log: &WebLog,
    limits: &ComparePlan,
) -> Result<Listed, RecipeError> {
    card.start(UNDERSTAND);
    let brief = understand(&ctx.model, &ctx.item.topic, &ctx.config.recipe).await?;
    let properties = propose_properties(&ctx.model, &brief, limits.properties).await?;
    card.done(UNDERSTAND);

    let searches = needs_search(&brief);
    if searches {
        card.start(FIND_OPTIONS);
    }
    let deadline = web_phase_deadline(ctx.config);
    let found = discover_in(log, &ctx.web, &ctx.model, &brief, limits, deadline).await?;
    if searches {
        card.done(FIND_OPTIONS);
    } else {
        card.skip(FIND_OPTIONS, "you named them");
    }

    let item_kind = item_kind(&brief);
    let mut notes = brief.notes;
    notes.extend(found.notes);
    let plan = RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: brief.ranked_by,
        alternatives: found.chosen,
        also_seen: found.also_seen,
        item_kind,
        properties,
    };
    let plan = usable(plan, "the proposed list", &mut notes)?;
    Ok(Listed {
        plan,
        excluded: Vec::new(),
        pages: found.pages,
        notes,
        deadline,
    })
}

/// What one option is, with the limits of the prompt: "small SUV in the UK".
/// It is saved with the plan, so an update searches within the same limits.
fn item_kind(brief: &Brief) -> String {
    within_limits(brief.subject.clone(), brief)
}

/// Let the gate review the list, if there is one. The time it takes is not web
/// time.
async fn review(
    ctx: &RecipeContext<'_>,
    card: &Card,
    listed: &mut Listed,
) -> Result<(), RecipeError> {
    let Some(gate) = &ctx.gate else {
        card.skip(YOUR_CHECK, "no review");
        return Ok(());
    };
    card.start(YOUR_CHECK);
    let asked = Instant::now();
    let proposed = &listed.plan;
    let decision = gate.review(ctx.item.name.as_str(), &ctx.item.topic, proposed.clone());
    let mut plan = match ctx.model.unless_cancelled(decision).await? {
        ReviewDecision::Approve(plan) => plan,
        ReviewDecision::Cancel => return Err(RecipeError::Cancelled),
    };
    listed.deadline = listed.deadline.map(|end| end + asked.elapsed());

    plan.kind = ResearchKind::Compare;
    let mut plan = usable(plan, "the reviewed list", &mut listed.notes)?;
    let known = proposed.alternatives.iter().chain(&proposed.also_seen);
    let known: HashSet<String> = known.map(|option| name_key(&option.name)).collect();
    for option in &mut plan.alternatives {
        option.yours |= !known.contains(&name_key(&option.name));
    }
    let kept: HashSet<String> = plan
        .alternatives
        .iter()
        .map(|option| name_key(&option.name))
        .collect();
    listed.excluded = proposed
        .alternatives
        .iter()
        .filter(|option| !kept.contains(&name_key(&option.name)))
        .cloned()
        .collect();
    listed.plan = plan;
    card.done(YOUR_CHECK);
    Ok(())
}

/// `plan` in its valid form, each option and property once.
///
/// # Arguments
/// * `source` - what the plan is, for the error.
/// * `notes` - gets a sentence when options are left out.
///
/// # Errors
/// [`RecipeError::Plan`] when it has no option or no property.
fn usable(
    plan: RecipePlan,
    source: &str,
    notes: &mut Vec<String>,
) -> Result<RecipePlan, RecipeError> {
    let mut plan = plan.normalised();
    let mut seen = HashSet::new();
    plan.alternatives
        .retain(|option| seen.insert(name_key(&option.name)));
    seen.clear();
    plan.properties
        .retain(|property| seen.insert(name_key(&property.name)));
    let missing = if plan.alternatives.is_empty() {
        "it has no option to compare"
    } else if plan.properties.is_empty() {
        "it has no property to compare on"
    } else {
        if plan.alternatives.len() > MAX_ALTERNATIVES {
            let left_out = plan.alternatives.split_off(MAX_ALTERNATIVES);
            let names: Vec<&str> = left_out.iter().map(|option| option.name.as_str()).collect();
            notes.push(format!(
                "A comparison holds {MAX_ALTERNATIVES} options, so these were left out: {}.",
                names.join(", ")
            ));
        }
        return Ok(plan);
    };
    Err(RecipeError::Plan {
        file: source.to_string(),
        reason: missing.to_string(),
    })
}

// -- The scores -----------------------------------------------------------

/// Settle the conflicts, score the cells and get the verdict.
async fn score(
    ctx: &RecipeContext<'_>,
    card: &Card,
    log: &WebLog,
    listed: Listed,
    researched: Researched,
) -> Result<Comparison, RecipeError> {
    card.start(SCORE);
    let Listed {
        plan,
        excluded,
        mut notes,
        ..
    } = listed;
    let mut cells = researched.cells;
    notes.extend(researched.notes);
    notes.extend(limits_met(ctx, &log.totals()));
    notes.extend(settle_conflicts(ctx, &plan, &mut cells).await?);
    let topic = ctx.item.topic.clone();
    let (scores, unscored) = score_cells(&ctx.model, &topic, &plan, &cells).await?;
    notes.extend(unscored);
    let mut comparison = Comparison {
        version: COMPARISON_VERSION,
        topic,
        plan,
        cells,
        scores,
        verdict: Verdict::default(),
        excluded,
        notes,
        window: ctx.web.age_window().map(|window| window.describe()),
    };
    let (verdict, dropped) = write_verdict(&ctx.model, &comparison).await?;
    comparison.verdict = verdict;
    comparison.notes.extend(dropped);
    card.done(SCORE);
    Ok(comparison)
}

/// Let the model choose among the values that disagree. Where it cannot, the
/// value that most sites give stays, and a sentence says so.
async fn settle_conflicts(
    ctx: &RecipeContext<'_>,
    plan: &RecipePlan,
    cells: &mut [Vec<Cell>],
) -> Result<Vec<String>, RecipeError> {
    let mut asks = Vec::new();
    for (option, cells) in plan.alternatives.iter().zip(cells) {
        asks.push(async move {
            let settled = resolve_conflicts(&ctx.model, &option.name, &plan.properties, cells);
            (&option.name, settled.await)
        });
    }
    let mut asks = stream::iter(asks).buffered(EXTRACT_CONCURRENCY);
    let mut notes = Vec::new();
    while let Some((name, settled)) = asks.next().await {
        match settled {
            Ok(()) => {}
            Err(e @ (RecipeError::Cancelled | RecipeError::NoModel)) => return Err(e),
            Err(e) => {
                tracing::warn!(error = %e, "research: conflicts keep their first choice");
                notes.push(format!(
                    "The model could not weigh the conflicting values for {name}, so the table \
                     shows the value that most sites give."
                ));
            }
        }
    }
    Ok(notes)
}

/// Sentences about the pages and searches the run went without.
fn limits_met(ctx: &RecipeContext<'_>, totals: &WebTotals) -> Vec<String> {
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
    notes
}

// -- The files ------------------------------------------------------------

/// Write the report, its companion and the comparison, and finish the run.
async fn write(
    ctx: &RecipeContext<'_>,
    card: &Card,
    totals: &WebTotals,
    comparison: &Comparison,
    pages: &[Source],
) -> Result<RunOutcome, ResearchError> {
    card.start(WRITE);
    let item = written_item(ctx, totals, comparison, pages);
    let body = if item.url_cloak {
        render_cloaked_report(comparison)
    } else {
        render_report(comparison)
    };
    let corpa = corpa_sections(totals, ctx.searches.used(), item.url_cloak);
    let document = ctx
        .manager
        .write_recipe_document(&item, &body, &corpa)
        .await?;
    // The same date as the report's, also when the day has just changed.
    let report = ResearchIo::find_research_md(ctx.root(), &item.name).await?;
    let stamp = report
        .file_stem()
        .and_then(|stem| stem.to_str()?.strip_prefix("RESEARCH-"))
        .map_or_else(
            || crate::io::dated_stamp(chrono::Utc::now()),
            str::to_string,
        );
    save_comparison(&comparison_path(ctx.root(), &item.name, &stamp), comparison).await?;
    card.done(WRITE);
    card.send(RecipeEvent::Now {
        text: String::new(),
        waiting: false,
    });
    ctx.finish(RecipeDone {
        document,
        item,
        pages: totals.read.len(),
        excluded: totals.dropped.len(),
        outside: totals.outside.len(),
        headline: standing(comparison, &comparison.ranking()),
    })
    .await
}

/// The item with the searches made and the pages behind the table: source `n`
/// of the report is source `n` of the item.
fn written_item(
    ctx: &RecipeContext<'_>,
    totals: &WebTotals,
    comparison: &Comparison,
    pages: &[Source],
) -> ResearchItem {
    let mut item = ctx.item.clone();
    item.sources.clear();
    item.set_queries(totals.searches.clone());
    for source in comparison.sources() {
        let page = pages.iter().find(|page| page.path_or_url() == source.url);
        if let Some(page) = page {
            item.add_source(page.clone());
        }
    }
    item
}

/// The run's searches and the pages it did not use, for the CORPA companion.
fn corpa_sections(totals: &WebTotals, searches: usize, cloak: bool) -> String {
    let mut out = format!("## Search Log\n\nSearches made: {searches}.\n\n");
    if totals.out_of_searches {
        out.push_str("The search limit was reached, so not every search below was made.\n\n");
    }
    for query in &totals.searches {
        out.push_str(&format!("- {}\n", clean_text(query)));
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
        let address = if cloak {
            cloak_url(&page.url)
        } else {
            clean_text(&page.url)
        };
        let mut reason = clean_text(&page.reason);
        if cloak {
            // The error of a failed fetch can hold the address again.
            reason = reason
                .replace("https://", "hxxps://")
                .replace("http://", "hxxp://");
        }
        out.push_str(&format!("| {address} | {reason} |\n"));
    }
    out.push('\n');
    out
}

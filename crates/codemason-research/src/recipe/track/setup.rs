//! What a tracker watches: the kind of item and the details recorded for each.
//!
//! The first run settles it and saves it as `plan.json`. Every later run works
//! from that file, so that its editions can be compared.
//!
//! Depends on [`crate::recipe::setup`] for the file and the review.

use std::collections::{BTreeSet, HashSet};

use serde::Deserialize;

use super::Snapshot;
use super::run::TrackStages;
use crate::recipe::compare::name_key;
use crate::recipe::evidence::{clean_value, fenced};
use crate::recipe::kind::ResearchKind;
use crate::recipe::model::{REPLY_RULES, RecipeError};
use crate::recipe::run::{Card, RecipeContext};
use crate::recipe::setup::{
    PLAN_FILE, Property, RecipePlan, ReviewDecision, load_plan_for, save_plan,
};

/// The most details recorded for each item.
pub const MAX_DETAILS: usize = 5;

/// What the model suggests to watch.
#[derive(Deserialize)]
struct Proposal {
    item_kind: String,
    #[serde(default)]
    details: Vec<ProposedDetail>,
}

#[derive(Deserialize)]
struct ProposedDetail {
    name: String,
    #[serde(default)]
    look_for: String,
}

/// The item's saved plan, or `None` when it has none.
///
/// `notes` gets a sentence when it was edited to hold too many details.
///
/// # Errors
/// Those of [`load_plan_for`], and [`RecipeError::Plan`] when the plan does not
/// say what to track.
pub(super) async fn saved_plan(
    ctx: &RecipeContext<'_>,
    notes: &mut Vec<String>,
) -> Result<Option<RecipePlan>, RecipeError> {
    let name = &ctx.item.name;
    let plan = load_plan_for(ctx.root(), name, ResearchKind::Track).await?;
    plan.map(|plan| usable(plan, &format!("{name}/{PLAN_FILE}"), notes))
        .transpose()
}

/// Agree what to watch, and save it.
///
/// # Arguments
/// * `previous` - the last snapshot, whose detail names are kept when the item
///   has lost its plan.
/// * `notes` - gets a sentence when details are left out.
///
/// # Errors
/// [`RecipeError::Cancelled`] when the review or the run is stopped,
/// [`RecipeError::Plan`] when the reviewed plan does not say what to track, and
/// those of the ask and of saving the file.
pub(super) async fn agree_plan(
    ctx: &RecipeContext<'_>,
    card: &Card,
    stages: &TrackStages,
    previous: Option<&Snapshot>,
    notes: &mut Vec<String>,
) -> Result<RecipePlan, RecipeError> {
    let recorded: BTreeSet<&str> = previous
        .iter()
        .flat_map(|snapshot| &snapshot.items)
        .flat_map(|item| item.details.keys().map(String::as_str))
        .collect();
    let named = &ctx.config.recipe.properties;
    let named = named.iter().map(String::as_str).chain(recorded);
    let told = notes.len();
    let mut plan = propose(ctx, named.collect(), notes).await?;
    card.notes(&notes[told..]);
    card.done(stages.prepare);

    match &ctx.gate {
        None => stages.skip_check(card, "no review"),
        Some(gate) => {
            stages.start_check(card);
            let decision = gate.review(ctx.item.name.as_str(), &ctx.item.topic, plan);
            plan = match ctx.model.unless_cancelled(decision).await? {
                ReviewDecision::Approve(plan) => plan,
                ReviewDecision::Cancel => return Err(RecipeError::Cancelled),
            };
            plan.kind = ResearchKind::Track;
            let told = notes.len();
            plan = usable(plan, "the reviewed list", notes)?;
            card.notes(&notes[told..]);
            stages.finish_check(card);
        }
    }
    save_plan(ctx.root(), &ctx.item.name, &plan).await?;
    Ok(plan)
}

/// Let the model say what an item is and which details to record. The details
/// in `named` come first and are always kept, up to the limit.
async fn propose(
    ctx: &RecipeContext<'_>,
    named: Vec<&str>,
    notes: &mut Vec<String>,
) -> Result<RecipePlan, RecipeError> {
    const WAITING_FOR: &str = "choosing what to watch";
    let system = format!("You set up a tracker of news on a topic. {REPLY_RULES}");
    let mut about = format!("Topic: {}", ctx.item.topic);
    if !named.is_empty() {
        about.push_str(&format!("\nDetails to record: {}", named.join(", ")));
    }
    let prompt = format!(
        "A tracker follows the separate things that a topic is about, such as model releases \
         or price changes. Say what one item to track is, in a few words, and name up to \
         {MAX_DETAILS} details to record for each item: short facts that pages state and that \
         can change later, such as a version, a price or a status. Start with the details \
         named below, if any, under exactly the names given.\n\
         Reply with a JSON object:\n\
         {{\"item_kind\": \"what one item is\", \"details\": [{{\"name\": \"a short name\", \
         \"look_for\": \"what to look for on a page\"}}]}}\n\nThe tracker:\n{}",
        fenced(&about),
    );
    let proposal: Proposal = ctx.model.ask_json(WAITING_FOR, &system, &prompt).await?;

    let look_for = |name: &str| {
        let key = name_key(name);
        let same = proposal.details.iter().find(|d| name_key(&d.name) == key);
        same.map(|detail| clean_value(&detail.look_for))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| clean_value(name))
    };
    let suggested = proposal.details.iter().map(|detail| detail.name.as_str());
    let mut properties = Vec::new();
    let mut seen = HashSet::new();
    let wanted = named.len();
    for (at, name) in named.into_iter().chain(suggested).enumerate() {
        // The user hears of a detail left out only when it is not a suggestion.
        let room = at < wanted || properties.len() < MAX_DETAILS;
        if room && seen.insert(name_key(name)) {
            properties.push(Property {
                look_for: look_for(name),
                // A tracker does not use the rest.
                ..Property::named(name)
            });
        }
    }
    let plan = RecipePlan {
        kind: ResearchKind::Track,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: proposal.item_kind,
        properties,
    };
    usable(plan, "the proposed list", notes)
}

/// `plan` in its valid form, each detail once and at most [`MAX_DETAILS`].
///
/// # Arguments
/// * `source` - what the plan is, for the error.
/// * `notes` - gets a sentence when details are left out.
///
/// # Errors
/// [`RecipeError::Plan`] when it does not say what an item is.
// reason: the module is private, and CI refuses an unreachable `pub`.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn usable(
    plan: RecipePlan,
    source: &str,
    notes: &mut Vec<String>,
) -> Result<RecipePlan, RecipeError> {
    let mut plan = plan.normalised();
    if plan.item_kind.is_empty() {
        return Err(RecipeError::Plan {
            file: source.to_string(),
            reason: "it does not say what to track".to_string(),
        });
    }
    let mut seen = HashSet::new();
    plan.properties
        .retain(|detail| seen.insert(name_key(&detail.name)));
    if plan.properties.len() > MAX_DETAILS {
        let left_out = plan.properties.split_off(MAX_DETAILS);
        let names: Vec<&str> = left_out.iter().map(|detail| detail.name.as_str()).collect();
        notes.push(format!(
            "A tracker records {MAX_DETAILS} details, so these were left out: {}.",
            names.join(", ")
        ));
    }
    Ok(plan)
}

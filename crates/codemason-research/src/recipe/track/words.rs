//! The words at the top of a newsletter, and what a model says about changes.
//!
//! No sentence of a model gets into a newsletter, because it could contradict
//! the lists. The model only picks the entries that matter most, by number, and
//! code writes the title, the opening and what happened to each. Without a
//! usable answer code picks too: what was removed, then what changed, then what
//! was added.
//!
//! Depends on [`super::diff`] for the lists.

use std::collections::BTreeSet;

use serde_json::Value;

use super::Changes;
use crate::recipe::compare::cells::numbers_differ;
use crate::recipe::evidence::{clean_name, clean_text, clean_value, fenced};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};

/// The most highlights of a newsletter.
const MAX_HIGHLIGHTS: usize = 3;

/// The most entries a prompt lists.
const LISTED_ENTRIES: usize = 60;

/// The words of a newsletter that are not its lists. Plain text: the renderer
/// escapes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Newsletter {
    /// Its title, without the period.
    pub title: String,
    /// What follows the counts: the main news.
    pub opening: String,
    /// A sentence on each of the entries that matter most.
    pub highlights: Vec<String>,
}

impl Newsletter {
    /// The words of a newsletter about `topic` without any news.
    #[must_use]
    pub fn plain(topic: &str) -> Self {
        Self {
            title: format!("What's new in {}", clean_text(topic)),
            ..Self::default()
        }
    }

    /// The words of a newsletter about `topic` whose main news are `facts`, the
    /// first one before all.
    pub(super) fn about(topic: &str, facts: Vec<String>) -> Self {
        let main = facts.first().map(|fact| format!("The main news: {fact}"));
        Self {
            opening: main.unwrap_or_default(),
            highlights: facts,
            ..Self::plain(topic)
        }
    }
}

/// The facts code picks for the top of a newsletter.
pub(super) fn first_facts(changes: &Changes) -> Vec<String> {
    let mut facts = facts(changes);
    facts.truncate(MAX_HIGHLIGHTS);
    facts
}

/// Let the model pick the facts for the top of a newsletter, the most important
/// one first. It is not asked when there is nothing to choose, and
/// [`first_facts`] are used when it picks none.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`].
pub(super) async fn pick_facts(
    model: &RecipeModel,
    topic: &str,
    changes: &Changes,
) -> Result<Vec<String>, RecipeError> {
    let mut facts = facts(changes);
    facts.truncate(LISTED_ENTRIES);
    if facts.len() < 2 {
        return Ok(facts);
    }
    let listed = facts.iter().enumerate();
    let listed: Vec<String> = listed.map(|(at, fact)| format!("{at}: {fact}")).collect();
    let system = format!("You choose the main news of a newsletter. {REPLY_RULES}");
    let prompt = format!(
        "Pick up to {MAX_HIGHLIGHTS} of the numbered entries that matter most to someone who \
         follows the topic, the most important one first.\n\
         Reply with a JSON list of their numbers.\n\nThe newsletter:\n{}",
        fenced(&format!("Topic: {topic}\nEntries:\n{}", listed.join("\n"))),
    );
    let reply: Vec<Value> = model
        .ask_json("choosing the main news", &system, &prompt)
        .await?;
    let mut picked: Vec<usize> = Vec::new();
    for at in reply.iter().filter_map(index) {
        if at < facts.len() && !picked.contains(&at) && picked.len() < MAX_HIGHLIGHTS {
            picked.push(at);
        }
    }
    if picked.is_empty() {
        return Ok(first_facts(changes));
    }
    Ok(picked.into_iter().map(|at| facts[at].clone()).collect())
}

/// What happened, a sentence for each entry: removed, changed, then added.
fn facts(changes: &Changes) -> Vec<String> {
    let removed = changes.removed.iter().map(|(item, reason)| {
        let title = clean_name(&item.title);
        format!("{title} {}.", how_it_ended(&reason.value))
    });
    let changed = changes.changed.iter().map(|change| {
        let title = clean_name(&change.item.title);
        let details = change.details.iter().map(|detail| {
            let (before, after) = (&detail.before.value, &detail.after.value);
            let (before, after) = (clean_value(before), clean_value(after));
            format!("{} from {before} to {after}", clean_name(&detail.name))
        });
        let details = details.collect::<Vec<_>>().join("; ");
        match (change.back, details.is_empty()) {
            (true, true) => format!("{title} is back."),
            (true, false) => format!("{title} is back: {details}."),
            (false, _) => format!("{title} changed: {details}."),
        }
    });
    let added = changes.added.iter().map(|item| {
        let title = clean_name(&item.title);
        match item.ending.as_ref().map(|end| end.evidence.value.as_str()) {
            Some(how) => format!("{title} was added, and {}.", how_it_already_ended(how)),
            None if item.ended => format!("{title} was added, and has already ended."),
            None => format!("{title} was added."),
        }
    });
    removed.chain(changed).chain(added).collect()
}

/// `how` of an ending as the rest of a sentence. A snapshot edited by hand can
/// have any words there.
fn how_it_ended(how: &str) -> String {
    match how {
        "withdrawn" | "replaced" => format!("was {how}"),
        _ => "has ended".to_string(),
    }
}

/// [`how_it_ended`] for an item that is new to the reader.
pub(super) fn how_it_already_ended(how: &str) -> String {
    match how {
        "withdrawn" | "replaced" => format!("has already been {how}"),
        _ => "has already ended".to_string(),
    }
}

/// Ask for which of the changed details the earlier and the new value can both be
/// true: the same in other words, or with more, less or another part of the
/// detail. Values that each hold numbers and have none in common stay a change,
/// whatever the model says.
///
/// # Returns
/// The item id and detail name of each, for
/// [`take_back_changes`](super::take_back_changes). The model can only point at
/// a change, so it cannot make one.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`].
pub(super) async fn both_hold(
    model: &RecipeModel,
    changes: &Changes,
) -> Result<BTreeSet<(String, String)>, RecipeError> {
    let details: Vec<_> = changes
        .changed
        .iter()
        .flat_map(|change| change.details.iter().map(move |detail| (change, detail)))
        .collect();
    if details.is_empty() {
        return Ok(BTreeSet::new());
    }
    let listed: Vec<String> = details
        .iter()
        .enumerate()
        .map(|(at, (change, detail))| {
            format!(
                "{at}: {}, {}: before \"{}\", now \"{}\"",
                clean_name(&change.item.title),
                clean_name(&detail.name),
                detail.before.value,
                detail.after.value
            )
        })
        .collect();
    let system = format!("You compare recorded values. {REPLY_RULES}");
    let prompt = format!(
        "Each numbered line at the end has an earlier and a new value of one detail. Give the \
         numbers of the lines whose two values can both be true: they say the same in other \
         words, such as \"$20\" and \"from 20 USD\", or the new one only gives more detail, less \
         detail or another part of it, such as \"March 2027\" and \"31 March 2027\", or \"free for \
         low incomes, a loan for others\" and \"open to all households\". Leave out a line where \
         something changed, so that the earlier value is wrong now, such as \"open\" and \
         \"closed\", or \"7,500\" and \"9,000\" for the same thing. When in doubt, leave the line \
         out.\n\
         Reply with a JSON list of numbers, or [] when there is none.\n\nThe values:\n{}",
        fenced(&listed.join("\n")),
    );
    let same: Vec<Value> = model
        .ask_json("checking what really changed", &system, &prompt)
        .await?;
    Ok(same
        .iter()
        .filter_map(|at| details.get(index(at)?))
        .filter(|(_, detail)| !numbers_differ(&detail.before.value, &detail.after.value))
        .map(|(change, detail)| (change.item.id.clone(), detail.name.clone()))
        .collect())
}

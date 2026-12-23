//! What the model writes for a newsletter, and what it may say about changes.
//!
//! The lists of a newsletter are facts from code, so the model gets as little
//! room as possible to contradict them:
//!
//! - It never writes what happened to an item. A highlight is a number that
//!   points at an entry of the lists, plus a sentence on why it matters: code
//!   writes the fact before it.
//! - Counts and the period are written by code.
//! - A sentence of the model is dropped when it holds a number that is not part
//!   of the topic or an item's title, a number word, or a word for a change,
//!   such as "added" or "withdrawn". A title is held to the same rule.
//!
//! What is left can still be a poor sentence, but not a count or a change that
//! the lists do not have.
//!
//! Depends on [`super::diff`] for the lists.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use super::Changes;
use crate::recipe::compare::render::sentences;
use crate::recipe::compare::without_names;
use crate::recipe::evidence::{clean_name, clean_text, fenced};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};

/// The most highlights in a newsletter.
const MAX_HIGHLIGHTS: usize = 3;

/// The most sentences of the model in the opening.
const OPENING_SENTENCES: usize = 2;

/// The longest sentence of the model, in characters.
const SENTENCE_CHARS: usize = 300;

/// The most entries shown to the model.
const LISTED_ENTRIES: usize = 60;

/// Words that count, or that say something changed. A sentence of the model
/// with one of them is dropped.
const CLAIMS: &[&str] = &[
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "dozen",
    "dozens",
    "hundred",
    "hundreds",
    "thousand",
    "thousands",
    "million",
    "billion",
    "both",
    "several",
    "many",
    "few",
    "most",
    "all",
    "every",
    "none",
    "no",
    "nothing",
    "new",
    "newer",
    "newest",
    "newly",
    "half",
    "double",
    "doubles",
    "doubled",
    "twice",
    "triple",
    "tripled",
    "halved",
    "add",
    "adds",
    "added",
    "addition",
    "additions",
    "remove",
    "removes",
    "removed",
    "removal",
    "removals",
    "withdraw",
    "withdraws",
    "withdrawn",
    "withdrew",
    "withdrawal",
    "withdrawals",
    "discontinue",
    "discontinues",
    "discontinued",
    "end",
    "ends",
    "ended",
    "retire",
    "retires",
    "retired",
    "replace",
    "replaces",
    "replaced",
    "cancelled",
    "canceled",
    "change",
    "changes",
    "changed",
    "unchanged",
    "raise",
    "raises",
    "raised",
    "rise",
    "rises",
    "rose",
    "increase",
    "increases",
    "increased",
    "decrease",
    "decreases",
    "decreased",
    "fall",
    "falls",
    "fell",
    "drop",
    "drops",
    "dropped",
    "cut",
    "cuts",
    "lower",
    "lowers",
    "lowered",
    "higher",
    "cheaper",
    "dearer",
    "launch",
    "launches",
    "launched",
    "release",
    "releases",
    "released",
    "arrive",
    "arrives",
    "arrived",
    "return",
    "returns",
    "returned",
    "confirmed",
    "unconfirmed",
];

/// The words of a newsletter. Every text is plain: the renderer escapes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Newsletter {
    /// Its title, without the period, which code adds.
    pub title: String,
    /// What follows the counts in the opening paragraph. May be empty.
    pub opening: String,
    /// Up to three highlights.
    pub highlights: Vec<String>,
}

impl Newsletter {
    /// The words of a newsletter on `topic` that no model helped with.
    #[must_use]
    pub fn plain(topic: &str) -> Self {
        Self {
            title: format!("What's new in {}", clean_text(topic)),
            ..Self::default()
        }
    }
}

/// The model's reply. Loose, so that one odd highlight does not cost the rest.
#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    title: String,
    #[serde(default)]
    opening: String,
    #[serde(default)]
    highlights: Vec<Pick>,
}

#[derive(Deserialize)]
struct Pick {
    #[serde(default)]
    entry: Value,
    #[serde(default)]
    why: String,
}

/// Let the model write the words of a newsletter about `changes`.
///
/// Without an item that was added, changed or removed there is nothing to write
/// about, and the model is not asked.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`]. [`Newsletter::plain`] can then take
/// the place of the words.
pub(super) async fn write_words(
    model: &RecipeModel,
    topic: &str,
    changes: &Changes,
) -> Result<Newsletter, RecipeError> {
    let mut words = Newsletter::plain(topic);
    let mut entries = entries(changes);
    entries.truncate(LISTED_ENTRIES);
    if entries.is_empty() {
        return Ok(words);
    }
    let listed: Vec<String> = entries
        .iter()
        .enumerate()
        .map(|(at, (_, fact))| format!("{at}: {fact}"))
        .collect();
    let system = format!("You write the words of a newsletter. {REPLY_RULES}");
    let prompt = format!(
        "Write the title and the opening of a newsletter with the numbered entries at the end, \
         and pick up to {MAX_HIGHLIGHTS} entries that matter most to someone who follows the \
         topic. The title is a few words without a date. The opening is one or two sentences \
         on what the entries are about. For each pick, say in one sentence why it matters. \
         The newsletter itself says what happened to each entry and how many there are. So do \
         not write a number, a count, or that something was added, changed, removed or \
         released: such a sentence is not used.\n\
         Reply with a JSON object:\n\
         {{\"title\": \"...\", \"opening\": \"...\", \"highlights\": [{{\"entry\": the entry's \
         number, \"why\": \"...\"}}]}}\n\nThe newsletter:\n{}",
        fenced(&format!("Topic: {topic}\nEntries:\n{}", listed.join("\n"))),
    );
    let reply: Reply = model
        .ask_json("writing the newsletter", &system, &prompt)
        .await?;

    let mut known: Vec<&str> = entries.iter().map(|(title, _)| title.as_str()).collect();
    known.push(topic);
    let title = clean_name(&reply.title);
    let title = title.trim_end_matches(['.', ':', '!']);
    if !title.is_empty() && claims_nothing(title, &known) {
        words.title = title.to_string();
    }
    words.opening = kept_sentences(&reply.opening, &known, OPENING_SENTENCES);
    let mut picked = BTreeSet::new();
    for pick in &reply.highlights {
        let Some(at) = index(&pick.entry).filter(|at| *at < entries.len()) else {
            continue;
        };
        if words.highlights.len() < MAX_HIGHLIGHTS && picked.insert(at) {
            let why = kept_sentences(&pick.why, &known, 1);
            let highlight = format!("{}. {why}", entries[at].1);
            words.highlights.push(highlight.trim_end().to_string());
        }
    }
    Ok(words)
}

/// What happened, each entry as an item's title and the fact about it.
fn entries(changes: &Changes) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for item in &changes.added {
        let title = clean_name(&item.title);
        let fact = format!("Added: {title}");
        entries.push((title, fact));
    }
    for change in &changes.changed {
        let title = clean_name(&change.item.title);
        let mut facts: Vec<String> = Vec::new();
        if change.back {
            facts.push("it is back".to_string());
        }
        facts.extend(change.details.iter().map(|detail| {
            let (before, after) = (&detail.before.value, &detail.after.value);
            format!("{} was {before}, now {after}", detail.name)
        }));
        let fact = format!("Changed: {title} ({})", facts.join("; "));
        entries.push((title, fact));
    }
    for (item, reason) in &changes.removed {
        let title = clean_name(&item.title);
        let fact = format!("Removed: {title} ({})", reason.value);
        entries.push((title, fact));
    }
    entries
}

/// The first `most` sentences of `text` that claim nothing about the lists.
fn kept_sentences(text: &str, known: &[&str], most: usize) -> String {
    let text = clean_text(text);
    let kept = sentences(&text)
        .into_iter()
        .filter(|sentence| sentence.chars().count() <= SENTENCE_CHARS)
        .filter(|sentence| claims_nothing(sentence, known));
    kept.take(most).collect::<Vec<_>>().join(" ")
}

/// Whether `text` has no number but those in `known` names, and none of
/// [`CLAIMS`] outside them.
fn claims_nothing(text: &str, known: &[&str]) -> bool {
    let own = without_names(text, known);
    let lower = own.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric());
    !own.chars().any(char::is_numeric) && !words.any(|word| CLAIMS.contains(&word))
}

/// Ask which of the changed details only say the same in other words.
///
/// # Returns
/// The item id and detail name of each, for
/// [`take_back_changes`](super::take_back_changes). The model can only point at
/// a change, so it cannot make one.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`].
pub(super) async fn same_meaning(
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
         numbers of the lines whose two values mean the same in other words, such as \"$20\" \
         and \"from 20 USD\". When in doubt, leave the line out.\n\
         Reply with a JSON list of numbers, or [] when there is none.\n\nThe values:\n{}",
        fenced(&listed.join("\n")),
    );
    let same: Vec<Value> = model
        .ask_json("checking what really changed", &system, &prompt)
        .await?;
    Ok(same
        .iter()
        .filter_map(|at| details.get(index(at)?))
        .map(|(change, detail)| (change.item.id.clone(), detail.name.clone()))
        .collect())
}

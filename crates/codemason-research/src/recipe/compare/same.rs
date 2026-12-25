//! Telling when two names of a comparison are one alternative.
//!
//! Pages write a product's name in their own way: "Framework Desktop" on one is
//! "Framework's AMD Ryzen AI MAX+ 495 Desktop" on another. No rule on the words
//! tells these from "Galaxy S24" and "Galaxy S24 Ultra", which are two products.
//! So [`unite`] only uses the words to see whether there is a doubt, and asks the
//! model that one question, before the list is picked.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use super::discover::{Candidate, LISTED_CANDIDATES};
use super::understand::described;
use super::{Brief, name_key};
use crate::recipe::evidence::{Evidence, fenced};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel};

/// Make one candidate of those that name the same alternative.
///
/// The model is asked only when two names share a word that the subject does not
/// have. When it gives no usable answer, the candidates stay as they are.
///
/// # Arguments
/// * `model` - the run's model.
/// * `brief` - the prompt as read, for the subject and the user's options.
/// * `tally` - the options the pages name.
///
/// # Returns
/// The candidates, most separate sites first, and a sentence for the report on
/// each group that was made one.
///
/// # Errors
/// [`RecipeError::Cancelled`] when the run is stopped.
pub(super) async fn unite(
    model: &RecipeModel,
    brief: &Brief,
    tally: Vec<Candidate>,
) -> Result<(Vec<Candidate>, Vec<String>), RecipeError> {
    let doubtful = doubtful(&names(&tally, brief), tally.len(), &brief.subject);
    if doubtful.is_empty() {
        return Ok((tally, Vec::new()));
    }
    match ask(model, brief, &tally, &doubtful).await {
        Ok(groups) => Ok(merge_same(tally, &groups, brief)),
        Err(RecipeError::Cancelled) => Err(RecipeError::Cancelled),
        Err(e) => {
            tracing::warn!(error = %e, "research: the names were not checked for doubles");
            Ok((tally, Vec::new()))
        }
    }
}

/// The names that can be doubles: those of the tally that the model picks from,
/// then the user's options that no page names in the same words, each with its
/// number. The numbers of the user's options go on from the end of the whole
/// tally.
fn names<'a>(tally: &'a [Candidate], brief: &'a Brief) -> Vec<(usize, &'a str)> {
    let found = tally.iter().map(|candidate| candidate.name.as_str());
    let is_found = |name: &str| tally.iter().any(|c| name_key(&c.name) == name_key(name));
    let named = brief.named.iter().map(String::as_str);
    let named = (tally.len()..).zip(named);
    let named = named.filter(|(_, name)| !is_found(name));
    found
        .enumerate()
        .take(LISTED_CANDIDATES)
        .chain(named)
        .collect()
}

/// The numbers of the names that share a word with another name. Words of
/// `subject` do not count, because every name can have them, and neither do two
/// options of the user, whose numbers start at `named_from`: they are two.
fn doubtful(names: &[(usize, &str)], named_from: usize, subject: &str) -> Vec<usize> {
    let common = words(subject);
    let names: Vec<(usize, BTreeSet<String>)> = names
        .iter()
        .map(|(number, name)| (*number, &words(name) - &common))
        .collect();
    let shares = |number: usize, own: &BTreeSet<String>| {
        names.iter().any(|(other, words)| {
            *other != number && number.min(*other) < named_from && !own.is_disjoint(words)
        })
    };
    names
        .iter()
        .filter(|(number, own)| shares(*number, own))
        .map(|(number, _)| *number)
        .collect()
}

/// The words of `text` in lower case. One character says too little.
fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().nth(1).is_some())
        .map(str::to_string)
        .collect()
}

/// The groups of numbers that the model says are one alternative.
async fn ask(
    model: &RecipeModel,
    brief: &Brief,
    tally: &[Candidate],
    doubtful: &[usize],
) -> Result<Vec<Vec<usize>>, RecipeError> {
    let system = format!("You find double entries in a list of products. {REPLY_RULES}");
    let lines: Vec<String> = names(tally, brief)
        .into_iter()
        .filter(|(number, _)| doubtful.contains(number))
        .map(|(number, name)| {
            let evidence = tally.get(number).and_then(|found| found.evidence.first());
            match evidence.map(Evidence::quote_inline) {
                Some(quote) => format!("{number}: {name} - \"{quote}\""),
                None => format!("{number}: {name}"),
            }
        })
        .collect();
    let prompt = format!(
        "Pages wrote the numbered names at the end in their own words. Find the names that \
         mean one and the same alternative of this comparison.\n\
         Names are the same alternative when only the wording differs: with or without the \
         maker, an abbreviation, or with the processor, memory, storage, colour or year added \
         to the name of one product that is sold in several configurations. They are different \
         alternatives when they are separate models, sizes or generations with names of their \
         own, such as a Pro or Ultra model beside the plain one, or when the comparison is \
         about the configurations themselves. When you are not sure, they are different.\n\
         Reply with a JSON list that has one list of numbers for each group of names that are \
         the same, or [] when there is none:\n\
         [[first number, second number]]\n\n\
         The comparison:\n{}\n\nThe names:\n{}",
        described(brief, "The user's own options", &brief.named),
        fenced(&lines.join("\n")),
    );
    model
        .ask_json("checking for double names", &system, &prompt)
        .await
}

/// `tally` with each group of names made one candidate, and a sentence on each.
///
/// The one candidate has the user's spelling when the group has an option of the
/// user, or else the name with the most sites, the shortest of those. A number
/// that names nothing is ignored, a number used twice counts for the first group
/// only, and a group with two options of the user is left alone: the user named
/// them as two.
///
/// # Arguments
/// * `tally` - the options the pages name.
/// * `groups` - the names that are the same. A number is a place in `tally`, or
///   after its end one in the user's options.
/// * `brief` - the prompt as read, for the user's options.
#[must_use]
pub fn merge_same(
    tally: Vec<Candidate>,
    groups: &[Vec<usize>],
    brief: &Brief,
) -> (Vec<Candidate>, Vec<String>) {
    let found = tally.len();
    let mut left: Vec<Option<Candidate>> = tally.into_iter().map(Some).collect();
    let mut united = Vec::new();
    let mut notes = Vec::new();
    for group in groups {
        let numbers: BTreeSet<usize> = group.iter().copied().collect();
        let members: Vec<usize> = numbers
            .iter()
            .copied()
            .filter(|number| left.get(*number).is_some_and(Option::is_some))
            .collect();
        // The user's options in the group, by number or by name.
        let named: Vec<&String> = brief
            .named
            .iter()
            .enumerate()
            .filter(|(at, name)| {
                let is_member = |number: &usize| {
                    let candidate = left[*number].as_ref();
                    candidate.is_some_and(|c| name_key(&c.name) == name_key(name))
                };
                numbers.contains(&(found + at)) || members.iter().any(is_member)
            })
            .map(|(_, name)| name)
            .collect();
        if named.len() > 1 || members.is_empty() || members.len() + named.len() < 2 {
            continue;
        }
        let mut same: Vec<Candidate> = members
            .into_iter()
            .filter_map(|number| left[number].take())
            .collect();
        same.sort_by_key(|c| (Reverse(c.sites().len()), c.name.chars().count()));
        let name = named.first().map_or(&same[0].name, |name| *name).clone();
        let others: Vec<&str> = same
            .iter()
            .map(|candidate| candidate.name.as_str())
            .filter(|other| name_key(other) != name_key(&name))
            .collect();
        if !others.is_empty() {
            notes.push(format!(
                "{name} also stands for the name {}, which was taken to mean the same.",
                others.join(" and the name ")
            ));
        }
        let evidence = same.into_iter().flat_map(|c| c.evidence).collect();
        united.push(Candidate { name, evidence });
    }
    let mut tally: Vec<Candidate> = left.into_iter().flatten().chain(united).collect();
    tally.sort_by_key(|candidate| Reverse(candidate.sites().len()));
    (tally, notes)
}

//! Reading the prompt of a comparison, and proposing what to compare on.
//!
//! Depends on [`crate::recipe::model`] for the asks and
//! [`crate::recipe::depth_plan`] for the number stated in the prompt.

use std::collections::HashSet;

use serde::Deserialize;

use super::{REPLY_RULES, distinct_names, name_key, names_in};
use crate::recipe::depth_plan::{MAX_ALTERNATIVES, stated_count};
use crate::recipe::evidence::{clean_name, clean_value};
use crate::recipe::kind::RecipeOptions;
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::recipe::setup::{Better, Property};

/// How options are ranked when the prompt does not say.
pub const DEFAULT_RANKING: &str = "most often recommended";

/// The weight of a property the user asked for and the model did not describe:
/// the middle of 1 to 5.
const DEFAULT_WEIGHT: u8 = 3;

/// What the prompt of a comparison asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    /// What is compared: "small SUV vehicles".
    pub subject: String,
    /// The number of options the prompt asks for, at most
    /// [`MAX_ALTERNATIVES`].
    pub count: Option<usize>,
    /// Limits the options must keep to, in the prompt's words: "in the UK".
    pub limits: Vec<String>,
    /// The options the user named, each once, at most [`MAX_ALTERNATIVES`].
    pub named: Vec<String>,
    /// The properties the user asked to compare on, each once.
    pub properties: Vec<String>,
    /// What "top" or "best" means here.
    pub ranked_by: String,
    /// The user named options and wants others found too.
    pub open_ended: bool,
    /// Plain sentences for the report about how the prompt was taken.
    pub notes: Vec<String>,
}

/// The model's reading of the prompt.
#[derive(Deserialize)]
struct Reading {
    subject: String,
    count: Option<usize>,
    limits: Vec<String>,
    named: Vec<String>,
    properties: Vec<String>,
    ranked_by: Option<String>,
    open_ended: bool,
}

/// Read `topic` into a [`Brief`].
///
/// Options and properties given as flags come before those in the prompt. An
/// option the model reads from the prompt counts only when its words are there.
///
/// # Arguments
/// * `model` - the run's model.
/// * `topic` - the prompt as typed.
/// * `options` - the options and properties given as flags.
///
/// # Errors
/// Those of [`RecipeModel::ask_json`].
pub async fn understand(
    model: &RecipeModel,
    topic: &str,
    options: &RecipeOptions,
) -> Result<Brief, RecipeError> {
    let system = format!("You read a request to compare options. {REPLY_RULES}");
    let prompt = format!(
        "Read the request at the end. Reply with this JSON object:\n\
         {{\"subject\": \"what is compared, without the number and the limits\",\n \
         \"count\": how many options it asks for, or null when it gives no number,\n \
         \"limits\": [\"each limit on the options, in its own words, such as \
         in the UK or under 30,000 pounds\"],\n \
         \"named\": [\"each specific option it names, spelled exactly as in the request\"],\n \
         \"properties\": [\"each property it asks to compare on\"],\n \
         \"ranked_by\": \"what top or best means here, such as best-selling, best-reviewed \
         or cheapest\", or null when it does not say,\n \
         \"open_ended\": true when it wants options beyond the ones it names, such as their \
         competitors; otherwise false}}\n\
         Use [] for a list it says nothing about. Do not add options or properties of your \
         own.\n\nThe request:\n```text\n{}\n```",
        crate::document::neutralise_fenced_body(topic)
    );
    let reading: Reading = model
        .ask_json("understanding the request", &system, &prompt)
        .await?;

    let mut notes = Vec::new();
    let (in_prompt, invented): (Vec<_>, Vec<_>) = reading
        .named
        .into_iter()
        .partition(|name| named_by_user(topic, name));
    let mut named = distinct_names(options.alternatives.iter().chain(&in_prompt));
    let known: HashSet<String> = named.iter().map(|name| name_key(name)).collect();
    for name in distinct_names(&invented) {
        if !known.contains(&name_key(&name)) {
            notes.push(format!(
                "\"{name}\" was not taken as one of your options, because the topic does not \
                 name it in those words."
            ));
        }
    }
    if named.len() > MAX_ALTERNATIVES {
        notes.push(format!(
            "You named {} options; the first {MAX_ALTERNATIVES} were used.",
            named.len()
        ));
        named.truncate(MAX_ALTERNATIVES);
    }
    // The code's reading of "top 5" comes first: the cost shown before the run
    // used it. The model adds "five best", but its count of the options that
    // are named asks for nothing.
    let read = reading.count.filter(|count| *count > named.len());
    if let Some(asked) = read.filter(|count| *count > MAX_ALTERNATIVES) {
        notes.push(format!(
            "You asked for {asked} options; a comparison holds at most {MAX_ALTERNATIVES}."
        ));
    }
    let subject = Some(clean_value(&reading.subject)).filter(|subject| !subject.is_empty());
    let ranked_by = reading.ranked_by.map(|basis| clean_value(&basis));
    Ok(Brief {
        subject: subject.unwrap_or_else(|| clean_value(topic)),
        count: stated_count(topic).or(read.map(|count| count.min(MAX_ALTERNATIVES))),
        limits: reading
            .limits
            .iter()
            .map(|limit| clean_value(limit))
            .filter(|limit| !limit.is_empty())
            .collect(),
        named,
        properties: distinct_names(options.properties.iter().chain(&reading.properties)),
        ranked_by: ranked_by
            .filter(|basis| !basis.is_empty())
            .unwrap_or_else(|| DEFAULT_RANKING.to_string()),
        open_ended: reading.open_ended,
        notes,
    })
}

/// Whether the prompt names `name`: as it is, or in separate words, as "Nissan
/// Juke and Qashqai" names a Nissan Qashqai.
fn named_by_user(topic: &str, name: &str) -> bool {
    names_in(topic, name)
        || (!name.trim().is_empty() && name.split_whitespace().all(|word| names_in(topic, word)))
}

/// What to compare the options on: the user's properties first, in their
/// order, then the model's suggestions.
///
/// # Arguments
/// * `model` - the run's model.
/// * `brief` - the prompt as read.
/// * `limit` - the most properties. It holds back suggestions only: every
///   property the user asked for is kept.
///
/// # Errors
/// Those of [`RecipeModel::ask_json`], and [`RecipeError::BadReply`] when the
/// user gave no property and the model has none either.
pub async fn propose_properties(
    model: &RecipeModel,
    brief: &Brief,
    limit: usize,
) -> Result<Vec<Property>, RecipeError> {
    const WAITING_FOR: &str = "choosing what to compare";
    let limit = limit.max(brief.properties.len());
    let system = format!("You choose what options are compared on. {REPLY_RULES}");
    let prompt = format!(
        "List up to {limit} properties that matter most to someone choosing between these \
         options, and that reviews and specification pages state. Start with the properties \
         the user asked for, if any, under exactly the names given.\n\
         Reply with a JSON list of objects:\n\
         [{{\"name\": \"a short name\", \"look_for\": \"what to look for on a page, with the \
         unit\", \"better\": \"higher\", \"lower\" or \"judgement\" when it is not a number, \
         \"weight\": how much it matters, from 1 to 5}}]\n\n{}\
         The user asked for: {}\n",
        described(brief),
        list_or_none(&brief.properties),
    );
    let proposed: Vec<Property> = model.ask_json(WAITING_FOR, &system, &prompt).await?;

    let mut properties: Vec<Property> = brief
        .properties
        .iter()
        .map(|name| {
            let key = name_key(name);
            let described = proposed.iter().find(|p| name_key(&p.name) == key);
            Property {
                name: name.clone(),
                look_for: described.map_or_else(|| name.clone(), |p| look_for(p, name)),
                better: described.map_or(Better::Judgement, |p| p.better),
                weight: described.map_or(DEFAULT_WEIGHT, |p| p.weight),
            }
        })
        .collect();
    let mut seen: HashSet<String> = properties.iter().map(|p| name_key(&p.name)).collect();
    for property in proposed {
        let name = clean_name(&property.name);
        if properties.len() < limit && !name.is_empty() && seen.insert(name_key(&name)) {
            properties.push(Property {
                look_for: look_for(&property, &name),
                name,
                ..property
            });
        }
    }
    if properties.is_empty() {
        return Err(RecipeError::BadReply {
            stage: WAITING_FOR.to_string(),
        });
    }
    Ok(properties)
}

/// What to look for, or the property's name when the model left it blank.
fn look_for(property: &Property, name: &str) -> String {
    Some(clean_value(&property.look_for))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| name.to_string())
}

/// The lines of a prompt that say what is compared.
pub(super) fn described(brief: &Brief) -> String {
    format!(
        "Compared: {}\nLimits: {}\nRanked by: {}\n",
        brief.subject,
        list_or_none(&brief.limits),
        brief.ranked_by,
    )
}

/// `items` in one line, or "none".
pub(super) fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join("; ")
    }
}

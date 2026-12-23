//! Reading the prompt of a comparison, and proposing what to compare on.
//!
//! Depends on [`crate::recipe::model`] for the asks and
//! [`crate::recipe::depth_plan`] for the number stated in the prompt.

use std::collections::HashSet;

use serde::Deserialize;

use super::{distinct_names, find_name, name_key, names_in};
use crate::recipe::depth_plan::{MAX_ALTERNATIVES, stated_count};
use crate::recipe::evidence::{clean_name, clean_value, fenced};
use crate::recipe::kind::RecipeOptions;
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel};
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
/// option the model reads from the prompt counts only when its words are there;
/// one whose words are there in two places is noted.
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
         own.\n\nThe request:\n{}",
        fenced(topic)
    );
    let reading: Reading = model
        .ask_json("understanding the request", &system, &prompt)
        .await?;

    let (mut named, mut notes) = named_options(topic, &options.alternatives, reading.named);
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

/// The user's options, each once, with the notes about how they were read: the
/// `flagged` ones, then those of `listed` that `topic` names, in its order.
///
/// `listed` is the model's reading. Its order changes nothing.
fn named_options(
    topic: &str,
    flagged: &[String],
    mut listed: Vec<String>,
) -> (Vec<String>, Vec<String>) {
    listed.sort();
    let items = items(topic);
    let mut in_topic = Vec::new();
    let mut elsewhere = Vec::new();
    for name in distinct_names(&listed) {
        match find_name(topic, &name).or_else(|| find_short(&items, &name)) {
            Some(at) => in_topic.push((at, name)),
            None => elsewhere.push(name),
        }
    }
    // Names in one piece settle first which words are already in use.
    let whole: Vec<&String> = flagged
        .iter()
        .chain(in_topic.iter().map(|(_, name)| name))
        .collect();
    let places = find_in_pieces(&items, &elsewhere, &whole);
    let mut notes = Vec::new();
    let mut in_pieces = Vec::new();
    for (name, place) in elsewhere.into_iter().zip(places) {
        if whole.iter().any(|other| name_key(other) == name_key(&name)) {
            continue;
        }
        if let Some(at) = place {
            notes.push(format!(
                "\"{name}\" was taken as one of your options from separate words of the topic."
            ));
            in_pieces.push((at, name));
        } else {
            notes.push(format!(
                "\"{name}\" was not taken as one of your options, because the topic does not \
                 name it in those words."
            ));
        }
    }
    in_topic.extend(in_pieces);
    in_topic.sort();
    let named = distinct_names(flagged.iter().chain(in_topic.iter().map(|(_, name)| name)));
    (named, notes)
}

/// The parts of `topic` between commas and joining words such as "and" and
/// "vs", as words with their place in it. Articles are left out.
pub(in crate::recipe) fn items(topic: &str) -> Vec<Vec<(usize, &str)>> {
    const JOINING: &[&str] = &["and", "or", "v", "vs", "versus", "with", "against", "to"];
    const ARTICLES: &[&str] = &["a", "an", "the"];
    const MARKS: &[char] = &[',', ';', '/', '&'];
    let mut items = vec![Vec::new()];
    let mut at = 0;
    for piece in topic.split_inclusive(|c: char| c.is_whitespace() || MARKS.contains(&c)) {
        let word = piece.trim_end_matches(|c: char| c.is_whitespace() || MARKS.contains(&c));
        let plain = word.trim_end_matches('.').to_lowercase();
        if JOINING.contains(&plain.as_str()) {
            items.push(Vec::new());
        } else if !word.is_empty() && !ARTICLES.contains(&plain.as_str()) {
            items.extend(items.is_empty().then(Vec::new));
            if let Some(item) = items.last_mut() {
                item.push((at, word));
            }
        }
        if piece.ends_with(MARKS) {
            items.push(Vec::new());
        }
        at += piece.len();
    }
    items.retain(|item| !item.is_empty());
    items
}

/// Where the topic has a name of one or two characters in another case, as the
/// first or last word of an item: people type "go vs r".
fn find_short(items: &[Vec<(usize, &str)>], name: &str) -> Option<usize> {
    let key = name_key(name);
    if key.chars().count() > 2 {
        return None;
    }
    items
        .iter()
        .flat_map(|item| [item.first(), item.last()])
        .flatten()
        .find(|(_, word)| name_key(word) == key)
        .map(|(at, _)| *at)
}

/// Where the topic names each of `names` in two places, as "Nissan Juke and
/// Qashqai" names a Nissan Qashqai: an item starts with its last words, and the
/// words before them are in the option that item follows.
///
/// A name can depend on another: in "Tesla Model 3, Model Y and Model S" the
/// Model S has its first word from the Model 3 only because "Model Y" is a
/// shortened name too. So this goes over the names until none is added.
fn find_in_pieces(
    items: &[Vec<(usize, &str)>],
    names: &[String],
    whole: &[&String],
) -> Vec<Option<usize>> {
    // A single word is a shortened name, whatever the model says about it.
    let mut shortened: Vec<bool> = items.iter().map(|item| item.len() == 1).collect();
    let mut places = vec![None; names.len()];
    loop {
        let mut added = false;
        for (name, place) in names.iter().zip(&mut places) {
            if place.is_none()
                && let Some(item) = shortened_item(items, &shortened, name, whole)
            {
                shortened[item] = true;
                *place = Some(items[item][0].0);
                added = true;
            }
        }
        if !added {
            return places;
        }
    }
}

/// The item that is `name` without its first words, when the option it follows
/// has them.
///
/// The last words must not be part of another option in `whole`, and the first
/// ones are not looked for beyond an item that is not `shortened`: neither
/// "Nissan Juke and Ford Puma" nor "Nissan Juke, Ford Puma and Kuga" gives a
/// Nissan Puma or a Nissan Kuga.
fn shortened_item(
    items: &[Vec<(usize, &str)>],
    shortened: &[bool],
    name: &str,
    whole: &[&String],
) -> Option<usize> {
    let words: Vec<&str> = name.split_whitespace().collect();
    (1..words.len()).find_map(|split| {
        let first = words[..split].join(" ").to_lowercase();
        let last = words[split..].join(" ").to_lowercase();
        if whole.iter().any(|other| {
            name_key(other) != name_key(name) && names_in(&other.to_lowercase(), &last)
        }) {
            return None;
        }
        let last = name_key(&last);
        let is_last = |item: &[(usize, &str)]| {
            let words: String = item.iter().map(|(_, word)| name_key(word)).collect();
            words == last
        };
        // "16 Pro" is the item "16 Pro" rather than the start of "16 Pro Max".
        let at = items.iter().position(|item| is_last(item)).or_else(|| {
            items
                .iter()
                .position(|item| (1..item.len()).any(|end| is_last(&item[..end])))
        })?;
        for (item, shortened) in items[..at].iter().zip(shortened).rev() {
            let text: Vec<&str> = item.iter().map(|(_, word)| *word).collect();
            if names_in(&text.join(" ").to_lowercase(), &first) {
                return Some(at);
            }
            if !shortened {
                return None;
            }
        }
        None
    })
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
         \"weight\": how much it matters, from 1 to 5}}]\n\nThe comparison:\n{}",
        described(brief, "The user asked for", &brief.properties),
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

/// The fenced lines of a prompt that say what is compared, and last a line of
/// the user's `items` under `label`.
pub(super) fn described(brief: &Brief, label: &str, items: &[String]) -> String {
    fenced(&format!(
        "Compared: {}\nLimits: {}\nRanked by: {}\n{label}: {}",
        brief.subject,
        list_or_none(&brief.limits),
        brief.ranked_by,
        list_or_none(items),
    ))
}

/// `items` in one line, or "none".
fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join("; ")
    }
}

//! The cells of the comparison table: one option's value for one property.
//!
//! [`extract_page`] reads a page for an option's values and keeps only those
//! with a quote that is in the page. [`settle`] turns the values of several
//! pages into a [`Cell`], and [`resolve_conflicts`] lets the model choose among
//! values that disagree. It chooses by index, so it cannot write a value.
//!
//! Cells and properties go together by position: `cells[i]` is the cell of
//! `properties[i]`.
//!
//! Depends on [`crate::recipe::model`] for the asks and
//! [`crate::recipe::evidence`] for the quote check.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::discover::page_label;
use super::{REPLY_RULES, fenced, names_in};
use crate::recipe::evidence::{Evidence, clean_name, clean_value, fenced_page, same_value};
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::recipe::setup::Property;
use crate::source::Source;

/// Replies that only say that a page has no value. "none" and "not available"
/// are not among them: they are facts about an option.
const NOTHING_FOUND: &[&str] = &[
    "n/a",
    "unknown",
    "not stated",
    "not specified",
    "not mentioned",
    "not found",
    "not given",
    "not provided",
    "not listed",
    "none stated",
];

/// How well the pages back a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    /// Two or more sites give the same value.
    Agreed,
    /// One site gives it.
    Single,
    /// The pages give different values.
    Conflict,
    /// No checked quote was found.
    Missing,
}

/// One option's value for one property, with what backs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    /// How well the pages back it.
    pub state: CellState,
    /// The index in `values` of the value to show; `None` for a missing cell.
    /// A loaded cell can hold any number, so read it with `values.get`.
    pub chosen: Option<usize>,
    /// Every piece of evidence, in the order the pages were read.
    pub values: Vec<Evidence>,
}

/// The cell that `values` make.
///
/// Values are the same when they differ in case, spacing or end punctuation
/// only. All the same from two or more sites is [`CellState::Agreed`], from one
/// site [`CellState::Single`]; a page without a site counts for none. Any two
/// different values are a [`CellState::Conflict`], also from one site.
///
/// The chosen value is the first one. In a conflict it is the first of the
/// values that the most sites give, so the cell is usable without
/// [`resolve_conflicts`]. A value given twice by one URL is kept once.
///
/// # Arguments
/// * `values` - the evidence of every page for this cell.
#[must_use]
pub fn settle(values: Vec<Evidence>) -> Cell {
    let mut seen = HashSet::new();
    let values: Vec<Evidence> = values
        .into_iter()
        .filter(|found| seen.insert((found.value.clone(), found.url.clone())))
        .collect();
    // Each different value: where it first is, and the sites that give it.
    let mut groups: Vec<(usize, BTreeSet<&str>)> = Vec::new();
    for (index, found) in values.iter().enumerate() {
        let same = groups
            .iter()
            .position(|(first, _)| same_value(&values[*first].value, &found.value));
        let group = same.unwrap_or_else(|| {
            groups.push((index, BTreeSet::new()));
            groups.len() - 1
        });
        if !found.site.is_empty() {
            groups[group].1.insert(&found.site);
        }
    }
    let state = match groups.as_slice() {
        [] => CellState::Missing,
        [(_, sites)] if sites.len() >= 2 => CellState::Agreed,
        [_] => CellState::Single,
        [_, _, ..] => CellState::Conflict,
    };
    // `min_by_key` keeps the first of equals.
    let chosen = groups
        .iter()
        .min_by_key(|(_, sites)| std::cmp::Reverse(sites.len()))
        .map(|(first, _)| *first);
    Cell {
        state,
        chosen,
        values,
    }
}

/// Show the value at `index` of `cell`. The state stays: a conflict is still a
/// conflict.
///
/// Returns false, and changes nothing, when the cell has no such value.
pub fn choose(cell: &mut Cell, index: usize) -> bool {
    let exists = cell.state != CellState::Missing && index < cell.values.len();
    if exists {
        cell.chosen = Some(index);
    }
    exists
}

/// The properties whose cell is missing, in order. A property without a cell
/// counts as missing.
///
/// # Arguments
/// * `cells` - one option's cells, in the order of `properties`.
/// * `properties` - the properties of the comparison.
#[must_use]
pub fn empty_properties<'a>(cells: &[Cell], properties: &'a [Property]) -> Vec<&'a Property> {
    properties
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            cells
                .get(*index)
                .is_none_or(|cell| cell.state == CellState::Missing)
        })
        .map(|(_, property)| property)
        .collect()
}

/// One value as the model reads it from a page. The value and the quote are
/// loose, so that a number or a null does not cost the whole page.
#[derive(Deserialize)]
struct Reading {
    property: usize,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    quote: Value,
}

/// The values `page` states for `alternative`: one entry for each property, in
/// the order of `properties`, `None` where the page gives no checked value.
///
/// A value is kept when its quote is in the page, it says more than that
/// nothing was found, and every number in it is in the quote. A page that has
/// no text, or names the option in neither its title nor its text, is not
/// shown to the model.
///
/// # Arguments
/// * `model` - the run's model.
/// * `alternative` - the option's name.
/// * `properties` - what to read.
/// * `page` - a captured page.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`].
pub async fn extract_page(
    model: &RecipeModel,
    alternative: &str,
    properties: &[Property],
    page: &Source,
) -> Result<Vec<Option<Evidence>>, RecipeError> {
    let mut found: Vec<Option<Evidence>> = vec![None; properties.len()];
    let (Some(text), Some(body)) = (fenced_page(page), page.body()) else {
        return Ok(found);
    };
    let named = names_in(page.title(), alternative) || names_in(body, alternative);
    if properties.is_empty() || !named {
        return Ok(found);
    }
    let alternative = clean_name(alternative);
    let wanted: Vec<String> = properties
        .iter()
        .enumerate()
        .map(|(index, property)| {
            format!(
                "{index}: {} - {}",
                clean_name(&property.name),
                clean_value(&property.look_for)
            )
        })
        .collect();
    let asked = format!(
        "Option: {alternative}\nPage title: {}\nProperties:\n{}",
        clean_value(page.title()),
        wanted.join("\n")
    );
    let system = format!("You read web pages for a comparison. {REPLY_RULES}");
    let prompt = format!(
        "Read the page at the end for the option named below, and give its value for each \
         numbered property. The page may cover several products: give only values that the \
         page states for this option, not for another one or another version of it. Give each \
         value in a few words, with numbers written as the page writes them, and a short quote \
         copied word for word from the page: the words that state the value. Leave out a \
         property the page does not state.\n\
         Reply with a JSON list of objects, or [] when there is none:\n\
         [{{\"property\": the property's number, \"value\": \"the value\", \
         \"quote\": \"the words on the page\"}}]\n\n\
         The option and the properties:\n{}\n\nThe page:\n{text}",
        fenced(&asked),
    );
    let waiting_for = format!(
        "reading {alternative} on {}",
        page_label(page.path_or_url())
    );
    let readings: Vec<Reading> = model.ask_json(&waiting_for, &system, &prompt).await?;
    for reading in readings {
        if let Some(entry @ None) = found.get_mut(reading.property) {
            *entry = checked(page, &reading);
        }
    }
    Ok(found)
}

/// The evidence for a reading, or `None` when it does not hold up.
fn checked(page: &Source, reading: &Reading) -> Option<Evidence> {
    let value = match &reading.value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => return None,
    };
    if says_nothing(&value) {
        return None;
    }
    let evidence = Evidence::from_page(page, &value, reading.quote.as_str()?)?;
    let quoted = numbers(&evidence.quote);
    numbers(&evidence.value)
        .iter()
        .all(|number| quoted.contains(number))
        .then_some(evidence)
}

/// Whether `value` is blank, a dash or the like, or says nothing was found.
fn says_nothing(value: &str) -> bool {
    let value = value.trim().trim_end_matches(['.', '!']).to_lowercase();
    !value.chars().any(char::is_alphanumeric) || NOTHING_FOUND.contains(&value.as_str())
}

/// The numbers in `text`, without the commas that group thousands: "1,216.5"
/// is one number, "1216.5".
fn numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let groups = |at: usize| (1..=3).all(|i| digit(at + i)) && !digit(at + 4);
    let mut numbers = Vec::new();
    let mut number = String::new();
    for (at, &c) in chars.iter().enumerate() {
        if c.is_ascii_digit() {
            number.push(c);
        } else if !number.is_empty() && c == ',' && groups(at) {
            // A thousands separator is not part of the number.
        } else if !number.is_empty() && matches!(c, '.' | ',') && digit(at + 1) {
            number.push(c);
        } else if !number.is_empty() {
            numbers.push(std::mem::take(&mut number));
        }
    }
    if !number.is_empty() {
        numbers.push(number);
    }
    numbers
}

/// The model's choice in one conflict.
#[derive(Deserialize)]
struct Choice {
    property: usize,
    choice: usize,
}

/// Let the model choose the value of each of an option's conflicts, in one ask.
///
/// Only [`Cell::chosen`] changes. A cell the model gives no usable index for
/// keeps the choice [`settle`] made. Without a conflict there is no ask.
///
/// # Arguments
/// * `model` - the run's model.
/// * `alternative` - the option's name.
/// * `properties` - the properties, in the order of `cells`.
/// * `cells` - the option's cells.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`], with the cells unchanged.
pub async fn resolve_conflicts(
    model: &RecipeModel,
    alternative: &str,
    properties: &[Property],
    cells: &mut [Cell],
) -> Result<(), RecipeError> {
    let conflicts: Vec<String> = cells
        .iter()
        .zip(properties)
        .enumerate()
        .filter(|(_, (cell, _))| cell.state == CellState::Conflict)
        .map(|(index, (cell, property))| {
            let values: Vec<String> = cell
                .values
                .iter()
                .enumerate()
                .map(|(choice, found)| {
                    format!(
                        "  choice {choice}: {} - site: {} - published: {} - \"{}\"",
                        found.value,
                        found.site,
                        found.published.as_deref().unwrap_or("unknown"),
                        found.quote_inline()
                    )
                })
                .collect();
            format!(
                "property {index}: {} - {}\n{}",
                clean_name(&property.name),
                clean_value(&property.look_for),
                values.join("\n")
            )
        })
        .collect();
    if conflicts.is_empty() {
        return Ok(());
    }
    let alternative = clean_name(alternative);
    let system = format!("You check facts for a comparison. {REPLY_RULES}");
    let prompt = format!(
        "The pages' values disagree for the properties of the option at the end. For each \
         property, choose the value most likely to be right for this option now: go by how \
         directly the quote states it, how many sites give it and how recent the page is.\n\
         Reply with a JSON list of objects:\n\
         [{{\"property\": the property's number, \"choice\": the number of the value}}]\n\n\
         The option and the values:\n{}",
        fenced(&format!("Option: {alternative}\n{}", conflicts.join("\n"))),
    );
    let waiting_for = format!("settling values for {alternative}");
    let choices: Vec<Choice> = model.ask_json(&waiting_for, &system, &prompt).await?;
    let mut settled = HashSet::new();
    for Choice { property, choice } in choices {
        let conflict = cells
            .get_mut(property)
            .filter(|cell| cell.state == CellState::Conflict);
        // The first usable choice for a property counts.
        if let Some(cell) = conflict
            && !settled.contains(&property)
            && choose(cell, choice)
        {
            settled.insert(property);
        }
    }
    Ok(())
}

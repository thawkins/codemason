//! The cells of the comparison table: one option's value for one property.
//!
//! [`extract_page`] reads a page for an option's values and keeps only those
//! with a quote that is in the page and holds what the value says. [`settle`]
//! turns the values of several pages into a [`Cell`], and
//! [`resolve_conflicts`] lets the model choose among values that are worded
//! differently and say which of them fit the chosen one. It answers with
//! indexes, so it cannot write a value.
//!
//! Cells and properties go together by position: `cells[i]` is the cell of
//! `properties[i]`.
//!
//! Depends on [`crate::recipe::model`] for the asks and
//! [`crate::recipe::evidence`] for the quote check.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{name_key, named_in, names_in, without_names};
use crate::extract::SOURCE_CHARS;
use crate::recipe::evidence::{
    Evidence, clean_name, clean_value, fenced, fenced_page, join_thousands, same_value, visible,
};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};
use crate::recipe::setup::Property;
use crate::recipe::web::page_label;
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
    /// Two or more sites give the same value, or values that fit each other.
    Agreed,
    /// One site gives it.
    Single,
    /// The pages give values that do not fit each other.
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
    /// The indexes in `values` that [`resolve_conflicts`] found to belong to the
    /// chosen value: those that say it in other words, and itself. Empty when
    /// only equal values belong together, as in a file of an older version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub together: Vec<usize>,
}

impl Cell {
    /// The evidence for the value to show, or `None` for a missing cell. A
    /// choice that points nowhere, in a file edited by hand, is the first value.
    #[must_use]
    pub fn shown(&self) -> Option<&Evidence> {
        match self.state {
            CellState::Missing => None,
            CellState::Agreed | CellState::Single | CellState::Conflict => self
                .chosen
                .and_then(|chosen| self.values.get(chosen))
                .or_else(|| self.values.first()),
        }
    }

    /// The evidence by value, that for the shown value and those that fit it
    /// first. Only a conflict has more than one group.
    pub(super) fn shown_groups(&self) -> Vec<Vec<&Evidence>> {
        let Some(shown) = self.shown() else {
            return Vec::new();
        };
        if self.state != CellState::Conflict {
            return vec![self.values.iter().collect()];
        }
        let mut groups: Vec<Vec<&Evidence>> = vec![Vec::new()];
        for (at, found) in self.values.iter().enumerate() {
            if self.together.contains(&at) || same_value(&shown.value, &found.value) {
                groups[0].push(found);
                continue;
            }
            let same = groups[1..]
                .iter_mut()
                .find(|group| same_value(&group[0].value, &found.value));
            match same {
                Some(group) => group.push(found),
                None => groups.push(vec![found]),
            }
        }
        groups
    }
}

/// The cell that `values` make.
///
/// Values are the same when they differ in case, spacing, end punctuation or
/// the grouping of thousands only. All the same from two or more sites is
/// [`CellState::Agreed`], from one site [`CellState::Single`]; a page without
/// a site counts for none. Any two different values are a
/// [`CellState::Conflict`], also from one site.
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
        together: Vec::new(),
    }
}

/// Show the value at `index` of `cell`. The state stays: a conflict is still a
/// conflict. Values that belonged to another one no longer do.
///
/// Returns false, and changes nothing, when the cell has no such value.
pub fn choose(cell: &mut Cell, index: usize) -> bool {
    let exists = cell.state != CellState::Missing && index < cell.values.len();
    if exists {
        cell.chosen = Some(index);
        if !cell.together.contains(&index) {
            cell.together.clear();
        }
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
    #[serde(default)]
    property: Value,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    quote: Value,
}

/// The values `page` states for `alternative`: one entry for each property, in
/// the order of `properties`, `None` where the page gives no checked value.
///
/// A value is kept when it says more than that nothing was found and its quote
/// supports it:
///
/// - the quote is in the page, somewhere without cutting a number there or
///   the word that scales it;
/// - the quote does not name one of `others` without also naming the option;
/// - every number of the value is in the quote, with its sign and with any
///   thousand, million or billion that follows it there, also at the end of a
///   range;
/// - every currency sign of the value is in the quote.
///
/// Units are not checked. A page that has no text, or names the option in
/// neither its title nor the part of its text the model is shown, is not asked
/// about.
///
/// # Arguments
/// * `model` - the run's model.
/// * `alternative` - the option's name.
/// * `others` - the names of the other options of the comparison.
/// * `properties` - what to read.
/// * `page` - a captured page.
///
/// # Errors
/// The errors of [`RecipeModel::ask_json`].
pub async fn extract_page(
    model: &RecipeModel,
    alternative: &str,
    others: &[String],
    properties: &[Property],
    page: &Source,
) -> Result<Vec<Option<Evidence>>, RecipeError> {
    let mut found: Vec<Option<Evidence>> = vec![None; properties.len()];
    let (Some(text), Some(body)) = (fenced_page(page), page.body()) else {
        return Ok(found);
    };
    if properties.is_empty() || !is_named_on(page, alternative) {
        return Ok(found);
    }
    let names = Names::new(vec![alternative], others.iter().map(String::as_str));
    // The page as quotes are looked for in it: as it is, and without the names.
    let flat = flat(body);
    let texts = [
        flat.to_lowercase(),
        names.taken_out_of(&flat).to_lowercase(),
    ];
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
    let mut asked = format!(
        "Option: {alternative}\nPage title: {}\nProperties:\n{}",
        clean_value(page.title()),
        wanted.join("\n")
    );
    if !names.others.is_empty() {
        let others: Vec<String> = names.others.iter().map(|name| clean_name(name)).collect();
        asked.push_str(&format!(
            "\nOther products, whose values must not be given:\n{}",
            others.join("\n")
        ));
    }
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
        let entry = index(&reading.property).and_then(|property| found.get_mut(property));
        if let Some(entry @ None) = entry {
            *entry = checked(page, &texts, &names, &reading);
        }
    }
    Ok(found)
}

/// Whether `page` names `alternative` in its title or in the part of its text
/// that the model is shown.
pub(super) fn is_named_on(page: &Source, alternative: &str) -> bool {
    // What `fenced_page` shows of the body.
    let shown = |body: &str| body.trim().chars().take(SOURCE_CHARS).collect::<String>();
    names_in(page.title(), alternative)
        || page
            .body()
            .is_some_and(|body| names_in(&shown(body), alternative))
}

/// What a page is read for, by its names, and the others it can be mixed up
/// with: an option and those it is compared with, or a tracked item.
pub(crate) struct Names<'a> {
    /// What the subject is called.
    own: Vec<&'a str>,
    /// Without blank names and other spellings of `own`.
    others: Vec<&'a str>,
}

impl<'a> Names<'a> {
    /// The names `own` of one subject and those of `others`, which can hold
    /// some of its own again.
    pub(crate) fn new(own: Vec<&'a str>, others: impl IntoIterator<Item = &'a str>) -> Self {
        let keys: Vec<String> = own.iter().map(|name| name_key(name)).collect();
        let is_other = |name: &&str| {
            let key = name_key(name);
            !key.is_empty() && !keys.contains(&key)
        };
        let others = others.into_iter().filter(is_other).collect();
        Self { own, others }
    }

    /// `text` with a `|` where it names any of them, so that the numbers of a
    /// name do not join those after it: "iPhone 15 256 GB".
    fn taken_out_of(&self, text: &str) -> String {
        without_names(text, &self.all())
    }

    /// The subject's own first, then the others.
    fn all(&self) -> Vec<&'a str> {
        self.own.iter().chain(&self.others).copied().collect()
    }

    /// Whether `text` names the subject, and whether it names another one. A
    /// mention inside a longer listed name is one of the longer name only.
    pub(crate) fn named(&self, text: &str) -> (bool, bool) {
        let named = named_in(text, &self.all());
        let own = named.iter().any(|at| *at < self.own.len());
        let other = named.iter().any(|at| *at >= self.own.len());
        (own, other)
    }

    /// Whether `text` names one of the others and not the subject itself.
    pub(crate) fn only_others_in(&self, text: &str) -> bool {
        self.named(text) == (false, true)
    }
}

/// `text` as a quote has it, but with its line breaks kept: without invisible
/// and control characters, each run of whitespace one space, or one
/// newline where it holds a line break.
fn flat(text: &str) -> String {
    let line_break = |c| matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}');
    let text = visible(text);
    let lines: Vec<String> = text
        .split(line_break)
        .map(|line| {
            let mut line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            line.retain(|c| !c.is_control());
            line
        })
        .filter(|line| !line.is_empty())
        .collect();
    lines.join("\n")
}

/// The evidence for a reading, or `None` when it does not hold up.
///
/// # Arguments
/// * `texts` - the page's body [`flat`] and in lower case, with and without
///   the names.
fn checked(
    page: &Source,
    texts: &[String; 2],
    names: &Names<'_>,
    reading: &Reading,
) -> Option<Evidence> {
    let value = match &reading.value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => return None,
    };
    if says_nothing(&value) {
        return None;
    }
    let evidence = Evidence::from_page(page, &value, reading.quote.as_str()?)?;
    let quote = evidence.quote.to_lowercase();
    if !texts.iter().any(|text| holds_whole(text, &quote)) || names.only_others_in(&evidence.quote)
    {
        return None;
    }
    let mut quoted = numbers(&evidence.quote);
    quoted.extend(numbers(&names.taken_out_of(&evidence.quote)));
    let numbers_quoted = numbers(&evidence.value)
        .iter()
        .all(|number| quoted.iter().any(|found| found.supports(number)));
    (numbers_quoted && currencies_quoted(&evidence)).then_some(evidence)
}

/// Whether every currency sign of the value of `found` is in its quote.
fn currencies_quoted(found: &Evidence) -> bool {
    let mut signs = found.value.chars().filter(|&c| is_currency(c));
    signs.all(|c| found.quote.contains(c))
}

/// Whether the quote of `found` supports its value as far as [`extract_page`]
/// checks it without the names of options: it is in `page` without cutting a
/// number there, and holds every number and currency sign of the value.
pub(crate) fn quote_holds_value(page: &Source, found: &Evidence) -> bool {
    let text = page.body().map(flat).unwrap_or_default().to_lowercase();
    holds_whole(&text, &found.quote.to_lowercase())
        && numbers_backed(&found.value, &[&found.quote], &[])
        && currencies_quoted(found)
}

/// Whether `quote` is somewhere in `text` without cutting a number at either
/// end, or stopping before the word that scales its last number. A line break
/// of `text` is a space of the quote, but groups no digits.
fn holds_whole(text: &str, quote: &str) -> bool {
    // As long as `text`, so a place in one is the same place in the other.
    let searched = text.replace('\n', " ");
    let mut from = 0;
    while let Some(found) = searched[from..].find(quote) {
        let start = from + found;
        let end = start + quote.len();
        if !cuts_number(text, start) && !cuts_number(text, end) && !stops_before_scale(text, end) {
            return true;
        }
        let Some(first) = text[start..].chars().next() else {
            break;
        };
        from = start + first.len_utf8();
    }
    false
}

/// Whether a cut of `text` at the byte `at` goes through a number: between its
/// digits, at a decimal point or a thousands separator, or after its minus.
fn cuts_number(text: &str, at: usize) -> bool {
    let mut before = text[..at].chars().rev();
    let mut after = text[at..].chars();
    let (last, last_but_one) = (before.next(), before.next());
    let (next, next_but_one) = (after.next(), after.next());
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let point = |c: Option<char>| matches!(c, Some('.' | ','));
    let sign = last.is_some_and(|c| is_minus(c) || c == '.')
        && last_but_one.is_none_or(|c| opens(c) || is_minus(c))
        && (digit(next) || (next == Some('.') && digit(next_but_one)));
    (digit(last) && digit(next))
        || (digit(last) && point(next) && digit(next_but_one))
        || (digit(last_but_one) && point(last) && digit(next))
        || sign
        || (digit(last) && next == Some(' ') && digit(next_but_one) && groups(text, at))
        || (digit(last_but_one) && last == Some(' ') && digit(next) && groups(text, at - 1))
}

/// Whether `text` has a number before the byte `at` and, after it, a word that
/// scales that number. A bare "m" is not one: it can be metres.
fn stops_before_scale(text: &str, at: usize) -> bool {
    // Longer than any scale with the range before it.
    let after: Vec<char> = text[at..].chars().take(40).collect();
    text[..at].ends_with(|c: char| c.is_ascii_digit())
        && scale_after(&after).is_some_and(|scale| scale != Scale::M)
}

/// Whether the space at the byte `space` of `text` groups thousands, as
/// [`join_thousands`] reads the digits around it.
fn groups(text: &str, space: usize) -> bool {
    let numeric = |c: char| c.is_ascii_digit() || matches!(c, ' ' | ',' | '.');
    let start = text[..space].trim_end_matches(numeric).len();
    let rest = &text[space + 1..];
    let end = space + 1 + (rest.len() - rest.trim_start_matches(numeric).len());
    let apart = format!(
        "{} {}",
        join_thousands(&text[start..space]),
        join_thousands(&text[space + 1..end])
    );
    join_thousands(&text[start..end]) != apart
}

/// A hyphen or a minus sign.
const fn is_minus(c: char) -> bool {
    matches!(c, '-' | '\u{2212}')
}

/// Whether a sign or a point after `c` belongs to the number that follows.
fn opens(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | '[')
}

/// A currency sign.
const fn is_currency(c: char) -> bool {
    matches!(
        c,
        '$' | '\u{a2}'..='\u{a5}'
            | '\u{58f}'
            | '\u{60b}'
            | '\u{e3f}'
            | '\u{17db}'
            | '\u{20a0}'..='\u{20c0}'
            | '\u{fdfc}'
            | '\u{ff04}'
            | '\u{ffe1}'
            | '\u{ffe5}'
            | '\u{ffe6}'
    )
}

/// Whether `value` is blank, a dash or the like, or says nothing was found.
pub(crate) fn says_nothing(value: &str) -> bool {
    let value = value.trim().trim_end_matches(['.', '!']).to_lowercase();
    !value.chars().any(char::is_alphanumeric) || NOTHING_FOUND.contains(&value.as_str())
}

/// A word after a number that multiplies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    Thousand,
    Million,
    Billion,
    /// A bare "m": million, or metres.
    M,
}

/// A number of a text.
struct Number {
    /// Its digits, with "-" for a minus and "0" before a leading point.
    digits: String,
    scale: Option<Scale>,
}

impl Number {
    /// Whether this number of a quote backs `value`, a number of a value.
    fn supports(&self, value: &Self) -> bool {
        self.digits == value.digits
            && match self.scale {
                None | Some(Scale::M) => true,
                Some(Scale::Million) => matches!(value.scale, Some(Scale::Million | Scale::M)),
                Some(scale @ (Scale::Thousand | Scale::Billion)) => value.scale == Some(scale),
            }
    }

    /// The size of this number written out in one way, so that equal sizes are
    /// equal texts: "7.5k" and "7,500" are both "7500.".
    ///
    /// A bare "m" is read both ways, as million and as no scale (metres), so "5m"
    /// has two sizes and is the same number as "5 million" and as "5 metres".
    fn sizes(&self) -> Vec<String> {
        let zeros: &[usize] = match self.scale {
            None => &[0],
            Some(Scale::Thousand) => &[3],
            Some(Scale::Million) => &[6],
            Some(Scale::Billion) => &[9],
            Some(Scale::M) => &[0, 6],
        };
        zeros.iter().map(|zeros| self.scaled(*zeros)).collect()
    }

    /// The digits with the point moved right by `zeros` places, and without the
    /// zeros that add nothing at either end. A comma left by [`join_thousands`]
    /// is a decimal one. What has more than one point is no size and stays as it
    /// is, such as the version "1.2.3".
    fn scaled(&self, zeros: usize) -> String {
        let points = ['.', ','];
        let (sign, digits) = match self.digits.strip_prefix('-') {
            Some(digits) => ("-", digits),
            None => ("", self.digits.as_str()),
        };
        let (whole, part) = digits.split_once(points).unwrap_or((digits, ""));
        if part.contains(points) {
            return self.digits.clone();
        }
        let (moved, part) = part.split_at(zeros.min(part.len()));
        let whole = format!("{whole}{moved:0<zeros$}");
        let (whole, part) = (whole.trim_start_matches('0'), part.trim_end_matches('0'));
        format!("{sign}{whole}.{part}")
    }
}

/// The numbers in `text`, with their thousands joined: "1,216.5" and
/// "1 216.5" are both the number "1216.5". See [`join_thousands`].
///
/// A minus belongs to a number when it follows the start, a space or a
/// bracket: "20-30" is a range.
fn numbers(text: &str) -> Vec<Number> {
    numbers_scaled_by(text, scale_after)
}

/// [`numbers`], with `scale_after` to read the scale from what follows a number.
fn numbers_scaled_by(text: &str, scale_after: fn(&[char]) -> Option<Scale>) -> Vec<Number> {
    let chars: Vec<char> = join_thousands(text).chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    // Whether what is at `at` starts a word, so a sign or point there counts.
    let opened = |at: usize| at == 0 || opens(chars[at - 1]);
    let mut numbers = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if !digit(at) {
            at += 1;
            continue;
        }
        let mut start = at;
        let mut digits = String::new();
        if start > 0 && chars[start - 1] == '.' && (opened(start - 1) || is_minus(chars[start - 2]))
        {
            start -= 1;
            digits.push_str("0.");
        }
        if start > 0 && is_minus(chars[start - 1]) && opened(start - 1) {
            digits.insert(0, '-');
        }
        while digit(at) || (matches!(chars.get(at), Some('.' | ',')) && digit(at + 1)) {
            digits.push(chars[at]);
            at += 1;
        }
        let scale = scale_after(&chars[at..]);
        numbers.push(Number { digits, scale });
    }
    numbers
}

/// Whether `a` and `b` each hold numbers and have none in common, so that they
/// cannot be one value in other words: "349 litres" and "475 litres", but not
/// "March 2027" and "31 March 2027". It is their size that counts, not how they
/// are written: "7.5k" is "7,500", and "01" is "1".
pub(crate) fn numbers_differ(a: &str, b: &str) -> bool {
    let sizes = |text| -> Vec<String> {
        let numbers = numbers_scaled_by(text, any_scale_after);
        numbers.iter().flat_map(Number::sizes).collect()
    };
    let (a, b) = (sizes(a), sizes(b));
    !a.is_empty() && !b.is_empty() && !a.iter().any(|size| b.contains(size))
}

/// Whether every number of `text` is in one of the texts of `backing`, with its
/// sign and scale. Numbers that are part of one of `names` do not count.
pub(super) fn numbers_backed(text: &str, backing: &[&str], names: &[&str]) -> bool {
    let wanted = numbers(&without_names(text, names));
    if wanted.is_empty() {
        return true;
    }
    let mut found = Vec::new();
    for text in backing {
        found.extend(numbers(text));
        found.extend(numbers(&without_names(text, names)));
    }
    wanted
        .iter()
        .all(|number| found.iter().any(|found| found.supports(number)))
}

/// The scale of the number that `after` follows: its own word, or that of the
/// number that ends a range it starts, as in "26-30k" and "26 to 30 thousand".
fn scale_after(after: &[char]) -> Option<Scale> {
    scale(after).or_else(|| scale(after_range_end(after)?))
}

/// [`scale_after`], and also the spellings that the quote check does not take:
/// "5-million", "5 mn" and "5 mln".
fn any_scale_after(after: &[char]) -> Option<Scale> {
    let spelled = |after: &[char]| {
        let after = match after {
            [dash, rest @ ..] if is_minus(*dash) => rest,
            _ => unspaced(after),
        };
        match first_word(after).as_str() {
            "thousand" => Some(Scale::Thousand),
            "million" | "mn" | "mln" => Some(Scale::Million),
            "bn" | "billion" => Some(Scale::Billion),
            _ => None,
        }
    };
    scale_after(after)
        .or_else(|| spelled(after))
        .or_else(|| spelled(after_range_end(after)?))
}

/// The letters and digits that `text` starts with, in lower case.
fn first_word(text: &[char]) -> String {
    text.iter()
        .take_while(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// `text` without the one space it may start with.
fn unspaced(text: &[char]) -> &[char] {
    match text {
        [first, rest @ ..] if first.is_whitespace() => rest,
        _ => text,
    }
}

/// What follows the number that ends the range `after` goes on with; `None`
/// when it goes on with no range.
fn after_range_end(after: &[char]) -> Option<&[char]> {
    let rest = match unspaced(after) {
        [dash, rest @ ..] if is_minus(*dash) || *dash == '\u{2013}' => rest,
        ['t' | 'T', 'o' | 'O', space, rest @ ..] if space.is_whitespace() => rest,
        _ => return None,
    };
    let mut rest = unspaced(rest);
    if let [sign, after_sign @ ..] = rest
        && is_currency(*sign)
    {
        rest = unspaced(after_sign);
    }
    let digits = rest
        .iter()
        .enumerate()
        .take_while(|&(at, c)| {
            c.is_ascii_digit()
                || (at > 0
                    && matches!(c, '.' | ',')
                    && rest.get(at + 1).is_some_and(char::is_ascii_digit))
        })
        .count();
    (digits > 0).then(|| &rest[digits..])
}

/// The scale word that `after`, the text after a number, starts with.
fn scale(after: &[char]) -> Option<Scale> {
    match first_word(unspaced(after)).as_str() {
        "k" | "thousand" => Some(Scale::Thousand),
        "m" => Some(Scale::M),
        "million" => Some(Scale::Million),
        "bn" | "billion" => Some(Scale::Billion),
        _ => None,
    }
}

/// The model's answer for one conflict.
#[derive(Deserialize)]
struct Settled {
    #[serde(default)]
    property: Value,
    #[serde(default)]
    choice: Value,
    /// The values that fit the chosen one.
    #[serde(default)]
    same: Value,
}

/// Let the model choose the value of each of an option's conflicts, in one ask,
/// and say which other values fit it: "4-star" and "4/5".
///
/// The values that fit are kept in [`Cell::together`]. When all of a cell's do,
/// it is no conflict any more: it is [`CellState::Agreed`] from two or more
/// sites, else [`CellState::Single`]. Two values that each hold numbers and
/// have none in common are never put together, whatever the model says.
///
/// An answer that is not usable, or gives the number of no value, changes
/// nothing for its property, which keeps the choice [`settle`] made. Without a
/// conflict there is no ask.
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
        "The pages' values disagree, at least in their words, for the properties of the option at \
         the end. For each property, choose the value most likely to be right for this option \
         now: go by how directly the quote states it, how many sites give it and how recent the \
         page is.\n\
         Then list the other values that mean the same as the chosen one or fit with it, such as \
         \"4-star\" and \"4/5\", \"456 litres\" and \"up to 456 litres\", or two reviewers who \
         both find the ride comfortable. Values that a reader could not both believe differ, such \
         as \"349 litres\" and \"475 litres\", or \"firm\" and \"soft\". When in doubt, values \
         differ: leave them out.\n\
         Reply with a JSON list of objects:\n\
         [{{\"property\": the property's number, \"choice\": the number of the value, \
         \"same\": [the numbers of the values that fit it, or none]}}]\n\n\
         The option and the values:\n{}",
        fenced(&format!("Option: {alternative}\n{}", conflicts.join("\n"))),
    );
    let waiting_for = format!("settling values for {alternative}");
    let answers: Vec<Settled> = model.ask_json(&waiting_for, &system, &prompt).await?;
    let mut settled = HashSet::new();
    for answer in answers {
        let (Some(property), Some(choice)) = (index(&answer.property), index(&answer.choice))
        else {
            continue;
        };
        let conflict = cells
            .get_mut(property)
            .filter(|cell| cell.state == CellState::Conflict);
        // The first usable answer for a property counts.
        if let Some(cell) = conflict
            && !settled.contains(&property)
            && let Some(same) = fitting(&answer.same, cell.values.len())
            && choose(cell, choice)
        {
            settled.insert(property);
            put_together(cell, choice, &same);
        }
    }
    Ok(())
}

/// The indexes in the list `same`, or `None` when it is not a list of indexes
/// below `count`. A list left out is an empty one.
fn fitting(same: &Value, count: usize) -> Option<Vec<usize>> {
    match same {
        Value::Null => Some(Vec::new()),
        Value::Array(same) => {
            let known = |at: &Value| index(at).filter(|at| *at < count);
            same.iter().map(known).collect()
        }
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => None,
    }
}

/// Make the values at `same` of the conflict `cell` belong to the one at
/// `choice`, but for those whose numbers rule that out.
fn put_together(cell: &mut Cell, choice: usize, same: &[usize]) {
    let values = &cell.values;
    let mut together: Vec<usize> = Vec::new();
    for at in std::iter::once(&choice).chain(same) {
        let fits = |with: &usize| !numbers_differ(&values[*with].value, &values[*at].value);
        if !together.contains(at) && together.iter().all(fits) {
            let equal = |other: &usize| same_value(&values[*at].value, &values[*other].value);
            together.extend((0..values.len()).filter(|other| other == at || equal(other)));
        }
    }
    let of_choice =
        |at: &usize| *at == choice || same_value(&values[choice].value, &values[*at].value);
    if together.iter().all(of_choice) {
        return;
    }
    together.sort_unstable();
    together.dedup();
    if together.len() == values.len() {
        let sites: HashSet<&str> = values.iter().map(|found| found.site.as_str()).collect();
        cell.state = match sites.iter().filter(|site| !site.is_empty()).count() {
            0 | 1 => CellState::Single,
            _ => CellState::Agreed,
        };
    }
    cell.together = together;
}

//! The comparison of a condition step: how it is written, how it reads, and what
//! the answer is.
//!
//! [`decide`] is pure, so the same value always gets the same answer. Whatever it
//! cannot compare is [`Exit::Uncertain`] and never a yes or a no. Depends on
//! `serde_json`, and on [`crate::items`] and [`crate::template`] for the marks in
//! a text.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::Number;

use crate::items::{CUT_OUTPUT, STDERR, inside_fence};
use crate::model::Exit;
use crate::template::{Reference, has_cut_payload, inside_payload, references};

/// Most characters of a compared value that a reason shows.
const MAX_SHOWN_CHARS: usize = 200;

/// How a condition compares its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compare {
    /// The same text or number.
    Is,
    /// Another text or number.
    IsNot,
    /// The text has this part.
    Contains,
    /// The text does not have this part.
    NotContains,
    /// A larger number.
    MoreThan,
    /// The same or a larger number.
    AtLeast,
    /// A smaller number.
    LessThan,
    /// The same or a smaller number.
    AtMost,
}

impl Compare {
    /// Every comparison, in the order in which they are offered.
    pub const ALL: [Self; 8] = [
        Self::Is,
        Self::IsNot,
        Self::Contains,
        Self::NotContains,
        Self::MoreThan,
        Self::AtLeast,
        Self::LessThan,
        Self::AtMost,
    ];

    /// The comparison in words, as it stands between the two values.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::IsNot => "is not",
            Self::Contains => "contains",
            Self::NotContains => "does not contain",
            Self::MoreThan => "is more than",
            Self::AtLeast => "is at least",
            Self::LessThan => "is less than",
            Self::AtMost => "is at most",
        }
    }

    /// Whether it compares sizes, which only numbers have.
    pub const fn needs_number(self) -> bool {
        match self {
            Self::MoreThan | Self::AtLeast | Self::LessThan | Self::AtMost => true,
            Self::Is | Self::IsNot | Self::Contains | Self::NotContains => false,
        }
    }

    /// Whether it looks for a part of a text.
    pub const fn needs_text(self) -> bool {
        match self {
            Self::Contains | Self::NotContains => true,
            Self::Is
            | Self::IsNot
            | Self::MoreThan
            | Self::AtLeast
            | Self::LessThan
            | Self::AtMost => false,
        }
    }

    /// The words for a comparison that does not hold.
    const fn denied(self) -> &'static str {
        match self {
            Self::Is => "is not",
            Self::IsNot => "is",
            Self::Contains => "does not contain",
            Self::NotContains => "contains",
            Self::MoreThan => "is not more than",
            Self::AtLeast => "is not at least",
            Self::LessThan => "is not less than",
            Self::AtMost => "is not at most",
        }
    }

    /// Whether it holds for a value that stands in `order` to the other one.
    /// Only for the comparisons of numbers.
    const fn holds(self, order: Ordering) -> bool {
        match self {
            Self::Is => order.is_eq(),
            Self::IsNot => order.is_ne(),
            Self::MoreThan => order.is_gt(),
            Self::AtLeast => order.is_ge(),
            Self::LessThan => order.is_lt(),
            Self::AtMost => order.is_le(),
            Self::Contains | Self::NotContains => false,
        }
    }
}

/// What a condition compares its value with. The kind decides how: as a number
/// or as a text.
///
/// Two numbers are equal when they are the same number, however they are written. An
/// edit of a file sees them so too, and keeps what a person wrote.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum With {
    /// A number.
    Number(Number),
    /// A text.
    Text(String),
}

impl PartialEq for With {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => shortest(a) == shortest(b),
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Number(_), Self::Text(_)) | (Self::Text(_), Self::Number(_)) => false,
        }
    }
}

impl Eq for With {}

impl With {
    /// The number that `text` is, in its shortest form: 80 for `80.0`. `None` when it
    /// is none, or one that cannot be compared exactly.
    pub fn number(text: &str) -> Option<Self> {
        let number: Number = serde_json::from_str(text.trim()).ok()?;
        (!is_rounded(&number)).then(|| Self::Number(shortest(&number)))
    }

    /// The same, as far as `compare` allows: a number becomes its text, and a text
    /// the number that it is, or 0.
    #[must_use]
    pub fn fitted(self, compare: Compare) -> Self {
        match self {
            Self::Number(number) if compare.needs_text() => Self::Text(number.to_string()),
            Self::Text(text) if compare.needs_number() => {
                Self::number(&text).unwrap_or_else(|| Self::Number(0.into()))
            }
            with @ (Self::Number(_) | Self::Text(_)) => with,
        }
    }

    /// It as a person reads it: a text in quotes.
    fn words(&self) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Text(text) => quoted(text),
        }
    }
}

/// From here on an `f64` cannot hold every whole number.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// `number` without a fraction that is 0, so that the same number is always written
/// in the same way.
fn shortest(number: &Number) -> Number {
    let whole = number
        .as_f64()
        .filter(|it| number.is_f64() && it.fract() == 0.0 && it.abs() < EXACT)
        // Without an exponent and without a fraction; `-0` is 0 as well.
        .and_then(|it| format!("{it:.0}").parse::<i64>().ok());
    whole.map_or_else(|| number.clone(), Number::from)
}

/// Whether `number` is a whole number that lost digits when it was read: one that
/// does not fit 64 bits is kept as an `f64`, where several are the same.
pub(crate) fn is_rounded(number: &Number) -> bool {
    number.is_f64() && number.as_f64().is_none_or(|it| it.abs() >= EXACT)
}

/// A condition in words, such as `coverage.lines is at least 80`.
///
/// # Arguments
///
/// * `value` - the placeholder that the step reads.
/// * `field` - the field of it that is compared, which then is named alone.
pub fn condition_words(value: &str, field: Option<&str>, compare: Compare, with: &With) -> String {
    let what = match (field, references(value).unwrap_or_default().as_slice()) {
        (Some(field), _) => field.to_owned(),
        (None, [Reference::Input(name)]) => format!("input {name}"),
        (None, [Reference::StepOutput(step)]) => format!("output of {step}"),
        // A file with problems, or a new step.
        (None, _) => "no value".to_owned(),
    };
    format!("{what} {} {}", compare.words(), with.words())
}

/// Where the text of a compared value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueSource {
    /// An input, which can be the marked payload of a webhook.
    Input,
    /// A command: what the `Bash` tool returned. Only stdout counts.
    Command,
    /// The output of any other step.
    Other,
}

/// What a condition reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Value<'a> {
    /// The text that `value` of the step stands for.
    pub text: &'a str,
    /// What wrote it.
    pub source: ValueSource,
}

/// The answer of a condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// [`Exit::Yes`], [`Exit::No`] or [`Exit::Uncertain`].
    pub exit: Exit,
    /// Why, in one sentence.
    pub reason: String,
}

impl Decision {
    /// The answer when nothing could be compared, because of `reason`.
    pub fn uncertain(reason: impl Into<String>) -> Self {
        Self {
            exit: Exit::Uncertain,
            reason: reason.into(),
        }
    }
}

/// Compare a value.
///
/// # Arguments
///
/// * `value` - what the step reads.
/// * `field` - names separated by `.`, when one field of a JSON object is compared.
/// * `compare` - how.
/// * `with` - what with. Its kind decides whether numbers or texts are compared.
/// * `hidden` - the text that stands where a secret was hidden.
pub fn decide(
    value: Value<'_>,
    field: Option<&str>,
    compare: Compare,
    with: &With,
    hidden: &str,
) -> Decision {
    answer(value, field, compare, with, hidden).unwrap_or_else(Decision::uncertain)
}

/// See [`decide`]; the error is why it cannot be compared.
fn answer(
    value: Value<'_>,
    field: Option<&str>,
    compare: Compare,
    with: &With,
    hidden: &str,
) -> Result<Decision, String> {
    let text = written(value)?;
    let found = match field {
        Some(path) => field_of(text, path)?,
        None => Found::Text(text.to_owned()),
    };
    if matches!(&found, Found::Text(text) if text.contains(hidden)) {
        return Err(format!(
            "a part of the value was hidden because it looks like a secret ({hidden})"
        ));
    }
    let (shown, holds) = match with {
        With::Number(with) => {
            let number = found.number()?;
            let order = order(&number, with).ok_or("the numbers cannot be compared")?;
            (number.to_string(), compare.holds(order))
        }
        With::Text(with) => {
            let text = found.text()?;
            let (text, with) = (text.trim(), with.trim());
            let holds = match compare {
                Compare::Is => text == with,
                Compare::IsNot => text != with,
                Compare::Contains => text.contains(with),
                Compare::NotContains => !text.contains(with),
                Compare::MoreThan | Compare::AtLeast | Compare::LessThan | Compare::AtMost => {
                    return Err(format!("`{}` needs a number", compare.words()));
                }
            };
            (quoted(text), holds)
        }
    };
    let (exit, words) = if holds {
        (Exit::Yes, compare.words())
    } else {
        (Exit::No, compare.denied())
    };
    Ok(Decision {
        exit,
        reason: format!("{shown} {words} {}", with.words()),
    })
}

/// What an input or a step wrote, without the marks that were put around it.
fn written(value: Value<'_>) -> Result<&str, String> {
    let (text, is_cut) = match value.source {
        ValueSource::Command => {
            let text = printed(value.text)?;
            (text, text.lines().any(is_gap))
        }
        ValueSource::Input => {
            let text = inside_payload(value.text).unwrap_or(value.text);
            (text, has_cut_payload(value.text))
        }
        ValueSource::Other => (value.text, value.text.contains(CUT_OUTPUT)),
    };
    if is_cut {
        return Err("the value was cut because it is too long".to_owned());
    }
    Ok(text)
}

/// The standard output in what the `Bash` tool returned.
fn printed(returned: &str) -> Result<&str, String> {
    let output = returned
        .starts_with("Exit code: ")
        .then(|| returned.split_once("\n\n"))
        .flatten()
        .map(|(_, output)| output)
        .ok_or("there is no exit code, so the command did not run to its end")?;
    if output == "(no output)" {
        return Ok("");
    }
    let mut start = 0;
    for line in output.split_inclusive('\n') {
        if line.trim_end() == STDERR {
            return Ok(output.get(..start).unwrap_or_default());
        }
        start += line.len();
    }
    Ok(output)
}

/// Whether `line` is what the `Bash` tool writes in place of lines it left out.
fn is_gap(line: &str) -> bool {
    line.strip_prefix("... (")
        .and_then(|rest| rest.strip_suffix(" lines omitted) ..."))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|it| it.is_ascii_digit()))
}

/// A value that can be compared.
enum Found {
    Text(String),
    /// A number in JSON, which no longer says how it was written.
    Number(Number),
}

impl Found {
    fn number(self) -> Result<Number, String> {
        let number = match self {
            Self::Number(number) => number,
            Self::Text(text) => serde_json::from_str(text.trim())
                .map_err(|_| format!("{} is not a number", quoted(text.trim())))?,
        };
        if is_rounded(&number) {
            return Err(format!("{number} is too large to compare exactly"));
        }
        Ok(number)
    }

    fn text(self) -> Result<String, String> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Number(number) if number.is_f64() => Err(format!(
                "{number} can be written in several ways, so it cannot be compared as a text; \
                 choose Number"
            )),
            Self::Number(number) => Ok(number.to_string()),
        }
    }
}

/// The field at `path` of the JSON object that `text` consists of.
fn field_of(text: &str, path: &str) -> Result<Found, String> {
    use serde_json::Value as Json;

    let Ok(json @ Json::Object(_)) = serde_json::from_str(inside_fence(text)) else {
        return Err("the value is not a JSON object, so it has no fields".to_owned());
    };
    let mut names = path.split('.');
    let field = names.try_fold(&json, |within, name| within.as_object()?.get(name));
    let what = match field {
        None => return Err(format!("there is no field `{path}`")),
        Some(Json::String(text)) => return Ok(Found::Text(text.clone())),
        Some(Json::Bool(is_so)) => return Ok(Found::Text(is_so.to_string())),
        Some(Json::Number(number)) => return Ok(Found::Number(number.clone())),
        Some(Json::Null) => "null",
        Some(Json::Array(_)) => "a list",
        Some(Json::Object(_)) => "an object",
    };
    Err(format!(
        "the field `{path}` is {what}, which cannot be compared"
    ))
}

/// How `a` stands to `b`: exactly for whole numbers.
fn order(a: &Number, b: &Number) -> Option<Ordering> {
    let whole = |number: &Number| {
        let signed = number.as_i64().map(i128::from);
        signed.or_else(|| number.as_u64().map(i128::from))
    };
    match (whole(a), whole(b)) {
        (Some(a), Some(b)) => Some(a.cmp(&b)),
        (Some(_) | None, _) => a.as_f64()?.partial_cmp(&b.as_f64()?),
    }
}

/// The start of `text` in quotes, on one line.
fn quoted(text: &str) -> String {
    let mut chars = text.chars();
    let kept: String = (chars.by_ref().take(MAX_SHOWN_CHARS))
        .map(|it| if it.is_control() { ' ' } else { it })
        .collect();
    let more = if chars.next().is_some() { "..." } else { "" };
    format!("\"{kept}{more}\"")
}

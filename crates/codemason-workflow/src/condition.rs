//! The comparison of a condition step: how it is written and how it reads.
//!
//! Depends on `serde_json` and on [`crate::template`].

use serde::{Deserialize, Serialize};
use serde_json::Number;

use crate::template::{Reference, references};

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
}

/// What a condition compares its value with. The kind decides how: as a number
/// or as a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum With {
    /// A number.
    Number(Number),
    /// A text.
    Text(String),
}

impl With {
    /// It as a person reads it: a text in quotes.
    fn words(&self) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Text(text) => format!("\"{text}\""),
        }
    }
}

/// Whether `number` is a whole number that lost digits when it was read: one that
/// does not fit 64 bits is kept as an `f64`, where several are the same.
pub(crate) fn is_rounded(number: &Number) -> bool {
    /// From here on an `f64` cannot hold every whole number.
    const EXACT: f64 = 9_007_199_254_740_992.0;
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

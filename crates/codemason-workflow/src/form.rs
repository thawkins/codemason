//! The form of an Ask step: its fields and what each of them accepts.
//!
//! Labels, options and defaults are fixed texts of the file, so that no agent and no
//! webhook can put an answer into the form. [`Field::check`] is the one rule for what
//! counts as an answer, for the form on screen as for what is stored. Depends on
//! `serde`, `serde_json` and `thiserror`, and on [`crate::condition`] for a default
//! that is a text or a number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::condition::{With, is_rounded};

/// Most fields of a form.
pub const MAX_FIELDS: usize = 20;

/// Most options of a choice.
pub const MAX_OPTIONS: usize = 50;

/// Most bytes of one answer. As much as a prompt takes of one output.
pub const MAX_ANSWER_BYTES: usize = 32 * 1024;

/// Why a field does not accept what was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AnswerError {
    /// A required field is empty.
    #[error("needs an answer")]
    Missing,
    /// Not a number in the form that JSON allows.
    #[error("is not a number: write it like 1200 or 0.5")]
    NotANumber,
    /// A number that would be rounded.
    #[error("is too large to keep exactly")]
    TooLarge,
    /// A number with digits that would be lost.
    #[error("has more digits than can be kept exactly")]
    TooManyDigits,
    /// None of the options of a choice.
    #[error("is not one of the options")]
    NotAnOption,
    /// Neither `yes` nor `no`.
    #[error("must be yes or no")]
    NotYesOrNo,
    /// Over [`MAX_ANSWER_BYTES`].
    #[error("is longer than 32 KB")]
    TooLong,
}

/// What a field accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    /// Any text, also of several lines.
    Text,
    /// A number, as JSON writes one.
    Number,
    /// One of the options.
    Choice,
    /// Ticked or not.
    YesNo,
}

/// One field of a form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// The name by which later steps read the answer.
    pub name: String,
    /// What the person sees; the name when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What it accepts.
    #[serde(rename = "type")]
    pub kind: FieldType,
    /// A line under the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// Whether the form can be sent only with it filled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// What the field holds at first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<With>,
    /// What a choice offers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

impl Field {
    /// What the person sees as its name.
    pub fn shown_label(&self) -> &str {
        let label = self.label.as_deref();
        label
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(&self.name)
    }

    /// The same field with another type. What does not fit that type goes: the options,
    /// the starting value and that it is required. A choice starts with two options.
    #[must_use]
    pub fn with_type(mut self, kind: FieldType) -> Self {
        self.kind = kind;
        if kind != FieldType::Choice {
            self.options.clear();
        } else if self.options.is_empty() {
            self.options = vec!["option-1".to_owned(), "option-2".to_owned()];
        }
        self.required &= kind != FieldType::YesNo;
        self.default = self.default.take().filter(|default| self.accepts(default));
        self
    }

    /// What the field holds at first, as it would be typed.
    pub fn starting_text(&self) -> String {
        match (&self.default, self.kind) {
            (Some(With::Text(text)), _) => text.clone(),
            (Some(With::Number(number)), _) => number.to_string(),
            (None, FieldType::YesNo) => "no".to_owned(),
            (None, FieldType::Text | FieldType::Number | FieldType::Choice) => String::new(),
        }
    }

    /// The answer that `typed` is, as it is stored: a field that is not filled gives an
    /// empty text, or `null` for a number and a choice.
    ///
    /// # Errors
    /// [`AnswerError`] when the field does not accept it.
    pub fn check(&self, typed: &str) -> Result<Value, AnswerError> {
        let trimmed = typed.trim();
        if trimmed.is_empty() && self.kind != FieldType::YesNo {
            return match self.kind {
                _ if self.required => Err(AnswerError::Missing),
                FieldType::Text => Ok(Value::from("")),
                FieldType::Number | FieldType::Choice | FieldType::YesNo => Ok(Value::Null),
            };
        }
        match self.kind {
            FieldType::Text if trimmed.len() > MAX_ANSWER_BYTES => Err(AnswerError::TooLong),
            FieldType::Text => Ok(Value::from(trimmed)),
            FieldType::Number => match With::number(trimmed) {
                Some(With::Number(number)) if decimal(trimmed) != decimal(&number.to_string()) => {
                    Err(AnswerError::TooManyDigits)
                }
                Some(With::Number(number)) => Ok(Value::Number(number)),
                Some(With::Text(_)) | None if serde_json::from_str::<Number>(trimmed).is_ok() => {
                    Err(AnswerError::TooLarge)
                }
                Some(With::Text(_)) | None => Err(AnswerError::NotANumber),
            },
            FieldType::Choice if self.options.iter().any(|option| option == typed) => {
                Ok(Value::from(typed))
            }
            FieldType::Choice => Err(AnswerError::NotAnOption),
            FieldType::YesNo if typed == "yes" || typed == "no" => Ok(Value::from(typed)),
            FieldType::YesNo => Err(AnswerError::NotYesOrNo),
        }
    }

    /// Whether `default` is an answer that the field accepts.
    pub(crate) fn accepts(&self, default: &With) -> bool {
        match (self.kind, default) {
            (FieldType::Text, With::Text(text)) => text.len() <= MAX_ANSWER_BYTES,
            (FieldType::Number, With::Number(number)) => !is_rounded(number),
            (FieldType::Choice, With::Text(text)) => self.options.contains(text),
            (FieldType::YesNo, With::Text(text)) => text == "yes" || text == "no",
            (FieldType::Number, With::Text(_))
            | (FieldType::Text | FieldType::Choice | FieldType::YesNo, With::Number(_)) => false,
        }
    }

    /// Whether one of its fixed texts holds the start of a placeholder.
    pub(crate) fn has_placeholder(&self) -> bool {
        let default = match &self.default {
            Some(With::Text(text)) => Some(text),
            Some(With::Number(_)) | None => None,
        };
        let texts = [self.label.as_ref(), self.help.as_ref(), default];
        let mut texts = texts.into_iter().flatten().chain(&self.options);
        texts.any(|text| text.contains("{{"))
    }
}

/// A JSON number as its sign, its digits without zeros at either end, and the power of
/// ten of the last digit, so that `1.50` and `15e-1` are the same. `None` when the
/// exponent is out of any range.
fn decimal(number: &str) -> Option<(bool, String, i64)> {
    let (mantissa, exponent) = number.split_once(['e', 'E']).unwrap_or((number, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{}{fraction}", whole.trim_start_matches('-'));
    let digits = digits.trim_start_matches('0');
    let kept = digits.trim_end_matches('0');
    if kept.is_empty() {
        return Some((false, String::new(), 0));
    }
    let dropped = i64::try_from(digits.len() - kept.len()).ok()?;
    let fraction = i64::try_from(fraction.len()).ok()?;
    let exponent: i64 = exponent.parse().ok()?;
    let power = exponent.checked_add(dropped)?.checked_sub(fraction)?;
    Some((whole.starts_with('-'), kept.to_owned(), power))
}

/// What a form asks for, as a person reads it: the labels of its fields.
pub fn asked_for(fields: &[Field]) -> String {
    let labels: Vec<&str> = fields.iter().map(Field::shown_label).collect();
    labels.join(", ")
}

/// The answers of a form as one JSON object, in the order of its fields.
///
/// # Arguments
///
/// * `typed` - what was typed, by the name of the field. A field that is not in it has
///   what it holds at first. Names that the form does not have are ignored.
///
/// # Errors
/// Every field whose answer is not accepted, by its name, in the order of the form.
pub fn answers_json(
    fields: &[Field],
    typed: &BTreeMap<String, String>,
) -> Result<String, Vec<(String, AnswerError)>> {
    let mut members = Vec::with_capacity(fields.len());
    let mut bad = Vec::new();
    for field in fields {
        let checked = match typed.get(&field.name) {
            Some(typed) => field.check(typed),
            None => field.check(&field.starting_text()),
        };
        match checked {
            // `serde_json` sorts the members of an object, so it writes only the parts.
            Ok(answer) => members.push(format!("{}:{answer}", Value::from(field.name.as_str()))),
            Err(why) => bad.push((field.name.clone(), why)),
        }
    }
    if bad.is_empty() {
        Ok(format!("{{{}}}", members.join(",")))
    } else {
        Err(bad)
    }
}

/// The answer `field` in `output`, the stored answers of a form, as text. Empty for a
/// field that was not filled; `None` when `output` holds no such answer.
pub fn answer_text(output: &str, field: &str) -> Option<String> {
    let answers: Value = serde_json::from_str(output).ok()?;
    match answers.as_object()?.get(field)? {
        Value::Null => Some(String::new()),
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

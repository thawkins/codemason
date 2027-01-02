//! The form of an Ask step: its fields and what each of them accepts.
//!
//! Labels, options and defaults are fixed texts of the file, so that no agent and no
//! webhook can put an answer into the form. Depends on `serde`, and on
//! [`crate::condition`] for a default that is a text or a number.

use serde::{Deserialize, Serialize};

use crate::condition::{With, is_rounded};

/// Most fields of a form.
pub const MAX_FIELDS: usize = 20;

/// Most options of a choice.
pub const MAX_OPTIONS: usize = 50;

/// Most bytes of one answer. As much as a prompt takes of one output.
pub const MAX_ANSWER_BYTES: usize = 32 * 1024;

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

/// What a form asks for, as a person reads it: the labels of its fields.
pub fn asked_for(fields: &[Field]) -> String {
    let labels: Vec<&str> = fields.iter().map(Field::shown_label).collect();
    labels.join(", ")
}

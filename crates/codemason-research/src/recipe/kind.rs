//! The research types and the options a run of one takes.
//!
//! Depends only on `serde`.

use serde::{Deserialize, Serialize};

/// What a research run produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResearchKind {
    /// What is known about this topic?
    #[default]
    Report,
    /// Which of these options should I choose?
    Compare,
    /// What is new or different since last time?
    Track,
}

impl ResearchKind {
    /// The name used on the command line and in saved files.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Compare => "compare",
            Self::Track => "track",
        }
    }

    /// Parse a type from its name, ignoring case. Returns `None` for unknown values.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "report" => Some(Self::Report),
            "compare" => Some(Self::Compare),
            "track" => Some(Self::Track),
            _ => None,
        }
    }
}

/// The type of a run and what the user fixed in advance.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RecipeOptions {
    /// Which research type to run.
    pub kind: ResearchKind,
    /// Options to compare that the user named. Empty means find them.
    pub alternatives: Vec<String>,
    /// Properties to compare on that the user named. Empty means choose them.
    pub properties: Vec<String>,
    /// Do not pause for the user to review the plan.
    pub no_review: bool,
}

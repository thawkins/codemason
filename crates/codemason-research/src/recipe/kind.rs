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

/// The options of a run of type `research_type`, or why they do not fit it.
///
/// This is the one place the refusals live: the slash command, the CLI and the
/// HTTP API all ask here.
///
/// # Arguments
///
/// * `research_type` - the `--type` value; `None` means report.
/// * `alternatives` - the `--alternative` values, in order.
/// * `properties` - the `--property` values, in order.
/// * `no_review` - whether `--no-review` was given.
/// * `report_flags` - the report-only flags the user typed, by name.
///
/// # Errors
///
/// A message naming the unknown type, or the flag that does not fit the type.
pub fn recipe_options(
    research_type: Option<&str>,
    alternatives: &[String],
    properties: &[String],
    no_review: bool,
    report_flags: &[&str],
) -> Result<RecipeOptions, String> {
    let kind = match research_type {
        None => ResearchKind::Report,
        Some(value) => ResearchKind::parse(value)
            .ok_or_else(|| format!("unknown type `{value}`: expected report, compare or track"))?,
    };
    let clean = |values: &[String]| -> Vec<String> {
        values
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    };
    match kind {
        ResearchKind::Report => {
            if !alternatives.is_empty() {
                return Err("`--alternative` needs `--type compare`".to_string());
            }
            if !properties.is_empty() {
                return Err("`--property` needs `--type compare` or `--type track`".to_string());
            }
            if no_review {
                return Err("`--no-review` needs `--type compare` or `--type track`".to_string());
            }
        }
        ResearchKind::Compare | ResearchKind::Track => {
            if !report_flags.is_empty() {
                return Err(format!(
                    "`{}` cannot be used with `--type {}`: only a report run takes it",
                    report_flags.join("`, `"),
                    kind.as_str()
                ));
            }
            if kind == ResearchKind::Track && !alternatives.is_empty() {
                return Err("`--alternative` needs `--type compare`".to_string());
            }
        }
    }
    Ok(RecipeOptions {
        kind,
        alternatives: clean(alternatives),
        properties: clean(properties),
        no_review,
    })
}

/// Why item `name` of type `kind` cannot be continued, or `None` when it can.
#[must_use]
pub fn continue_refusal(kind: ResearchKind, name: &str) -> Option<String> {
    match kind {
        ResearchKind::Report => None,
        ResearchKind::Compare | ResearchKind::Track => Some(format!(
            "research/{name} is a `{}` item, which cannot be continued: use \
             `/research update {name}`, which keeps the same list",
            kind.as_str()
        )),
    }
}

/// Why the finished item `name` of type `from` cannot become one of type `to`,
/// or `None` when it can or already is one. Only a report can change, into a
/// tracker.
#[must_use]
pub fn type_change_refusal(from: ResearchKind, to: ResearchKind, name: &str) -> Option<String> {
    use ResearchKind::{Compare, Report, Track};
    match (from, to) {
        (Report, Report | Track) | (Compare, Compare) | (Track, Track) => None,
        (Report, Compare) | (Compare, Report | Track) | (Track, Report | Compare) => Some(format!(
            "research/{name} is a `{}` item and stays one: only a report can change its type, \
             into a tracker. Start the `{}` item under a new name",
            from.as_str(),
            to.as_str()
        )),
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

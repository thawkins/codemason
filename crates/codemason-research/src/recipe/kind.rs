//! The research types and the options a run of one takes.
//!
//! Depends only on `serde` and `thiserror`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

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

/// Why the options of a run do not fit its type.
///
/// Options are named by their flags. [`Display`](std::fmt::Display) gives the
/// words for a typed command, [`OptionsRefusal::worded`] those for another
/// front end.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{}", self.worded(&|flag| flag.to_string(), &|kind| format!("--type {}", kind.as_str())))]
pub enum OptionsRefusal {
    /// There is no such type.
    UnknownType(String),
    /// The option needs a run of one of these types.
    NeedsType {
        /// The flag.
        flag: &'static str,
        /// The types that take it.
        kinds: &'static [ResearchKind],
    },
    /// Only a report takes these options.
    ReportOnly {
        /// The flags.
        flags: Vec<String>,
        /// The type of the run.
        kind: ResearchKind,
    },
}

impl OptionsRefusal {
    /// The refusal in the words of a front end.
    ///
    /// # Arguments
    /// * `option` - what the front end calls the option with the given flag.
    /// * `type_option` - how a run of the given type is asked for there.
    #[must_use]
    pub fn worded(
        &self,
        option: &dyn Fn(&str) -> String,
        type_option: &dyn Fn(ResearchKind) -> String,
    ) -> String {
        match self {
            Self::UnknownType(value) => {
                format!("unknown type `{value}`: expected report, compare or track")
            }
            Self::NeedsType { flag, kinds } => {
                let kinds: Vec<String> = kinds
                    .iter()
                    .map(|kind| format!("`{}`", type_option(*kind)))
                    .collect();
                format!("`{}` needs {}", option(flag), kinds.join(" or "))
            }
            Self::ReportOnly { flags, kind } => {
                let options: Vec<String> = flags.iter().map(|flag| option(flag)).collect();
                format!(
                    "`{}` cannot be used with `{}`: only a report run takes it",
                    options.join("`, `"),
                    type_option(*kind)
                )
            }
        }
    }
}

/// The flags of the options that steer only the report pipeline, which
/// `--type compare` and `--type track` refuse (spec section 11).
const REPORT_ONLY_FLAGS: [&str; 19] = [
    "--mode",
    "--tier",
    "--format",
    "--iterations",
    "--chapter-count",
    "--template",
    "--brief",
    "--review-plan",
    "--clarify",
    "--max-queries",
    "--max-findings",
    "--from-url",
    "--from-file",
    "--use-local",
    "--use-specs",
    "--sources-dir",
    "--max-local-sources",
    "--local-concurrently",
    "--local-phase-timeout-secs",
];

/// The report-only flags that were given.
///
/// # Arguments
/// * `given` - for each of [`REPORT_ONLY_FLAGS`], in that order, whether it was.
pub(crate) fn given_report_flags(given: [bool; REPORT_ONLY_FLAGS.len()]) -> Vec<&'static str> {
    REPORT_ONLY_FLAGS
        .into_iter()
        .zip(given)
        .filter_map(|(flag, given)| given.then_some(flag))
        .collect()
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
/// An [`OptionsRefusal`] naming the unknown type, or the flag that does not fit
/// the type.
pub fn recipe_options(
    research_type: Option<&str>,
    alternatives: &[String],
    properties: &[String],
    no_review: bool,
    report_flags: &[&str],
) -> Result<RecipeOptions, OptionsRefusal> {
    let kind = match research_type {
        None => ResearchKind::Report,
        Some(value) => ResearchKind::parse(value)
            .ok_or_else(|| OptionsRefusal::UnknownType(value.to_string()))?,
    };
    let clean = |values: &[String]| -> Vec<String> {
        values
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    };
    let only_compare = OptionsRefusal::NeedsType {
        flag: "--alternative",
        kinds: &[ResearchKind::Compare],
    };
    let not_a_report = |flag| OptionsRefusal::NeedsType {
        flag,
        kinds: &[ResearchKind::Compare, ResearchKind::Track],
    };
    match kind {
        ResearchKind::Report => {
            if !alternatives.is_empty() {
                return Err(only_compare);
            }
            if !properties.is_empty() {
                return Err(not_a_report("--property"));
            }
            if no_review {
                return Err(not_a_report("--no-review"));
            }
        }
        ResearchKind::Compare | ResearchKind::Track => {
            if !report_flags.is_empty() {
                return Err(OptionsRefusal::ReportOnly {
                    flags: report_flags.iter().map(ToString::to_string).collect(),
                    kind,
                });
            }
            if kind == ResearchKind::Track && !alternatives.is_empty() {
                return Err(only_compare);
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

//! Scoring the cells of a comparison, ranking its options, and the verdict.
//!
//! The model scores one property at a time, for all options side by side
//! ([`score_cells`]). Code makes the ranking from that ([`rank`]). The model
//! then gives reasons for the option at the top, the best-for picks and the
//! pros and cons ([`write_verdict`]). It cannot change the ranking: code states
//! it, and drops a reason that speaks for another option.
//!
//! Scores and cells go together by position: `scores[a][p]` is the score of
//! `cells[a][p]`, for option `a` of the plan and its property `p`.
//!
//! Source support ([`cell_support`], [`option_support`]) says how well pages back
//! the values. It is shown beside them and changes no score and no place.
//!
//! Depends on [`crate::recipe::model`] for the asks and
//! [`crate::support`](mod@crate::support) for source support.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use futures::{StreamExt, stream};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::cells::numbers_backed;
use super::render::{TABLE_OPTIONS, citations, sentences};
use super::{Cell, CellState, name_key, name_spans, named_in, names_in};
use crate::recipe::evidence::{Evidence, clean_name, clean_value, fenced};
use crate::recipe::model::{REPLY_RULES, RecipeError, RecipeModel, index};
use crate::recipe::setup::{Alternative, Better, Property, RecipePlan};
use crate::support::{Copies, SiteType, Support, evidence_support, lenient_site_types};

/// The version written into [`Comparison::version`]. Raise it when an older
/// build would misread the file.
pub const COMPARISON_VERSION: u32 = 1;

/// The highest score.
const MAX_SCORE: u8 = 10;

/// Properties that are scored at the same time.
const ASKS_AT_ONCE: usize = 4;

/// The most reasons for the options at the top.
const MAX_REASONS: usize = 4;

/// Words that a name can have with a capital and that stand for no option.
const FUNCTION_WORDS: [&str; 32] = [
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "from", "i", "in", "is", "it",
    "its", "my", "no", "not", "of", "on", "or", "our", "so", "that", "the", "this", "to", "we",
    "with", "you", "your",
];

/// The most best-for picks.
const MAX_BEST_FOR: usize = 3;

/// The place of one option in the ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ranked {
    /// The option, as an index into the plan's alternatives.
    pub alternative: usize,
    /// The weighted average of its scores, 0 to 10; `None` without any.
    pub score: Option<f64>,
    /// The weight of its scored properties over the weight of all, 0 to 1.
    pub coverage: f64,
    /// It has a score and at least half coverage, so it can be recommended.
    pub eligible: bool,
}

impl Ranked {
    /// The score as it is shown: to one decimal, or "-" without one.
    #[must_use]
    pub fn score_text(&self) -> String {
        self.tenths()
            .map_or_else(|| "-".to_string(), |tenths| format!("{:.1}", tenths / 10.0))
    }

    /// The coverage as it is shown: a whole percentage, rounded down so that
    /// just under half does not read as half.
    #[must_use]
    pub fn coverage_text(&self) -> String {
        // The small addition is for 0.29 * 100 = 28.999999999999996.
        format!("{:.0}%", self.coverage.mul_add(100.0, 1e-9).floor())
    }

    /// The score in tenths, to the nearest whole one.
    fn tenths(&self) -> Option<f64> {
        self.score.map(|score| (score * 10.0).round())
    }
}

/// A finished comparison, as `COMPARISON-<date>.json` holds it.
///
/// It is read again later, perhaps after an edit by hand, so rows can have the
/// wrong length and an index can point nowhere: read them with `get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    /// [`COMPARISON_VERSION`].
    #[serde(default)]
    pub version: u32,
    /// The prompt as typed.
    pub topic: String,
    /// The options and properties compared.
    pub plan: RecipePlan,
    /// `cells[alternative][property]`.
    #[serde(default)]
    pub cells: Vec<Vec<Cell>>,
    /// `scores[alternative][property]`, 0 to 10. `None` for a missing cell and
    /// for one that could not be scored.
    #[serde(default, deserialize_with = "lenient_scores")]
    pub scores: Vec<Vec<Option<u8>>>,
    /// What the model concludes from it.
    #[serde(default)]
    pub verdict: Verdict,
    /// Options taken off the list in the review.
    #[serde(default)]
    pub excluded: Vec<Alternative>,
    /// Plain sentences about how the prompt was read and the run went.
    #[serde(default)]
    pub notes: Vec<String>,
    /// The line about the run's `--age` time span, as the report prints it.
    #[serde(default)]
    pub window: Option<String>,
    /// The type of each site behind the table, as [`cell_support`] uses it. A
    /// site that is missing, as in a file from before there were any, has the
    /// type of its rule, or is unknown.
    #[serde(default, deserialize_with = "lenient_site_types")]
    pub site_types: BTreeMap<String, SiteType>,
    /// The pages behind one cell that carry nearly the same text, which count once
    /// in [`cell_support`]. Two pages of different cells are not compared.
    #[serde(default)]
    pub copies: Copies,
}

/// Read the scores of a file that may have been edited by hand: a number
/// outside 0 to 10 is brought to the nearer end, and anything else is no score.
fn lenient_scores<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Vec<Option<u8>>>, D::Error> {
    let rows = Vec::<Vec<Value>>::deserialize(deserializer)?;
    let score = |value: &Value| {
        let score = value.as_f64()?.round();
        Some(score.clamp(0.0, f64::from(MAX_SCORE)) as u8)
    };
    Ok(rows
        .iter()
        .map(|row| row.iter().map(score).collect())
        .collect())
}

impl Comparison {
    /// The ranking of the plan's options by [`rank`], with the plan's weights.
    /// An option without a row of scores is there too, without a score.
    #[must_use]
    pub fn ranking(&self) -> Vec<Ranked> {
        let mut scores = self.scores.clone();
        scores.resize(self.plan.alternatives.len(), Vec::new());
        let weights: Vec<u8> = self.plan.properties.iter().map(|p| p.weight).collect();
        rank(&scores, &weights)
    }

    /// The pages behind the cells of the table, each once: source `n` of the
    /// References Index and of every citation is the entry at `n - 1`.
    ///
    /// They are in the order in which they first appear in the report's table,
    /// which is read row by row, five options at a time.
    #[must_use]
    pub fn sources(&self) -> Vec<&Evidence> {
        let options: Vec<usize> = (0..self.plan.alternatives.len()).collect();
        let mut seen = HashSet::new();
        let mut sources = Vec::new();
        for block in options.chunks(TABLE_OPTIONS) {
            for property in 0..self.plan.properties.len() {
                for cell in block.iter().filter_map(|&a| self.cell(a, property)) {
                    let shown = cell.shown_groups().into_iter().flatten();
                    sources.extend(shown.filter(|found| seen.insert(&found.url)));
                }
            }
        }
        sources
    }

    /// The cell of an option and a property, by index, if the table has it.
    pub(super) fn cell(&self, alternative: usize, property: usize) -> Option<&Cell> {
        self.cells.get(alternative)?.get(property)
    }

    /// The name of an option of the plan, by index.
    pub(super) fn name(&self, alternative: usize) -> &str {
        let option = self.plan.alternatives.get(alternative);
        option.map_or("", |option| &option.name)
    }
}

/// How well the pages back the value that a cell shows, or `None` for an empty
/// cell and one outside the table.
///
/// The pages are those that give the shown value or one that fits it. One that
/// gives another value makes the cell a conflict, which lowers the score. A maker's own page counts
/// more for a number, which is a property with a better direction, than for one
/// that is judged. The score follows from these pages and what the comparison
/// stores, so a reader of the file gets that of the report. It has no part in the
/// ranking.
///
/// # Arguments
/// * `comparison` - the comparison, with its site types and copies.
/// * `option` - the option, as an index into the plan's alternatives.
/// * `property` - the property, as an index into the plan's properties.
#[must_use]
pub fn cell_support(comparison: &Comparison, option: usize, property: usize) -> Option<Support> {
    let makers_facts = match comparison.plan.properties.get(property)?.better {
        Better::Higher | Better::Lower => true,
        Better::Judgement => false,
    };
    let cell = comparison.cell(option, property)?;
    let shown = cell.shown_groups().into_iter().next()?;
    evidence_support(
        &shown,
        &comparison.site_types,
        &comparison.copies,
        makers_facts,
        Some(cell.state == CellState::Conflict),
    )
}

/// The average of [`cell_support`] over the filled cells of an option, rounded
/// to the nearest tenth with a half up; `None` when no cell is filled.
///
/// # Arguments
/// * `comparison` - the comparison.
/// * `option` - the option, as an index into the plan's alternatives.
#[must_use]
pub fn option_support(comparison: &Comparison, option: usize) -> Option<f64> {
    let properties = 0..comparison.plan.properties.len();
    let scores: Vec<u32> = properties
        .filter_map(|property| cell_support(comparison, option, property))
        .map(|support| u32::from(support.score))
        .collect();
    let tenths = f64::from(scores.iter().sum::<u32>() * 10) / scores.len() as f64;
    (!scores.is_empty()).then(|| tenths.round() / 10.0)
}

/// What the model concludes from the ranking.
///
/// The texts are not escaped, and cite sources as `[n]`: `n` counts from 1 in
/// [`Comparison::sources`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// Why the option at the top of the ranking is the choice, or each of
    /// those that tie there: at most four. They do not say which one that is.
    /// Empty when the model gave none that holds up.
    #[serde(default)]
    pub reasons: Vec<Reason>,
    /// Who should pick something else: at most three.
    #[serde(default)]
    pub best_for: Vec<BestFor>,
    /// One entry for each alternative, in plan order.
    #[serde(default)]
    pub pros_cons: Vec<ProsCons>,
}

/// One reason for an option at the top of the ranking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    /// The option, as an index into the plan's alternatives.
    pub alternative: usize,
    /// The reason, in a sentence that stands on its own.
    pub text: String,
}

/// The best option for someone who cares most about one thing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BestFor {
    /// What they care about: "low running costs".
    pub need: String,
    /// The option, as an index into the plan's alternatives.
    pub alternative: usize,
}

/// What speaks for and against one option.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProsCons {
    /// What speaks for it.
    #[serde(default)]
    pub pros: Vec<String>,
    /// What speaks against it.
    #[serde(default)]
    pub cons: Vec<String>,
}

/// Rank options by the weighted average of their scores.
///
/// A missing score is left out of the average and lowers the coverage. Options
/// that cannot be recommended come after those that can. Within each group the
/// highest score is first, and scores that are equal to one decimal are in the
/// order of `scores`.
///
/// Any shape is accepted: scores without a weight are ignored, a weight
/// without a score is a missing one, and a score above 10 counts as 10.
///
/// # Arguments
/// * `scores` - `scores[alternative][property]`.
/// * `weights` - the weight of each property.
#[must_use]
pub fn rank(scores: &[Vec<Option<u8>>], weights: &[u8]) -> Vec<Ranked> {
    let total: u64 = weights.iter().map(|weight| u64::from(*weight)).sum();
    let mut ranked: Vec<Ranked> = scores
        .iter()
        .enumerate()
        .map(|(alternative, scores)| {
            let (mut covered, mut points) = (0, 0);
            for (score, weight) in scores.iter().zip(weights) {
                if let Some(score) = score {
                    covered += u64::from(*weight);
                    points += u64::from(*weight) * u64::from((*score).min(MAX_SCORE));
                }
            }
            let share = |part: u64, of: u64| (of > 0).then_some(part as f64 / of as f64);
            Ranked {
                alternative,
                score: share(points, covered),
                coverage: share(covered, total).unwrap_or_default(),
                eligible: covered > 0 && covered * 2 >= total,
            }
        })
        .collect();
    // Stable, so equals stay in plan order. `None` is below any score.
    ranked.sort_by(|a, b| {
        let scores = b.tenths().partial_cmp(&a.tenths());
        b.eligible
            .cmp(&a.eligible)
            .then(scores.unwrap_or(std::cmp::Ordering::Equal))
    });
    ranked
}

/// Whether two options share a place: their scores are equal to one decimal,
/// and both can be recommended or neither can.
#[must_use]
pub fn is_tie(a: &Ranked, b: &Ranked) -> bool {
    a.score.is_some() && a.tenths() == b.tenths() && a.eligible == b.eligible
}

/// The options at the top of `ranked`: one, several when they tie, or none
/// when no option can be recommended.
pub(super) fn leaders(ranked: &[Ranked]) -> Vec<&Ranked> {
    let Some(first) = ranked.first().filter(|first| first.eligible) else {
        return Vec::new();
    };
    ranked.iter().filter(|other| is_tie(first, other)).collect()
}

/// The place at `at` of `ranked` as it is shown: "2", "2=" when others share it,
/// or "-" for an option that cannot be recommended.
#[must_use]
pub fn rank_text(ranked: &[Ranked], at: usize) -> String {
    let Some(option) = ranked.get(at).filter(|option| option.eligible) else {
        return "-".to_string();
    };
    let tied = |other: &&Ranked| is_tie(option, other);
    let ahead = ranked[..at].iter().filter(tied).count();
    if ranked.iter().filter(tied).count() > 1 {
        format!("{}=", at - ahead + 1)
    } else {
        (at + 1).to_string()
    }
}

/// What the ranking says, in a plain sentence without the model. The names in it
/// are as the plan has them.
///
/// # Arguments
/// * `comparison` - the comparison that has the names.
/// * `ranked` - the ranking to put into words.
#[must_use]
pub fn standing(comparison: &Comparison, ranked: &[Ranked]) -> String {
    let leaders = leaders(ranked);
    let names: Vec<&str> = leaders
        .iter()
        .map(|leader| comparison.name(leader.alternative))
        .collect();
    match (leaders.as_slice(), names.as_slice()) {
        ([leader, _, ..], [first @ .., last]) => format!(
            "{} and {last} are tied at the top, with {} out of 10 each.",
            first.join(", "),
            leader.score_text()
        ),
        ([leader], [name]) => {
            let beaten = ranked.iter().any(|other| other.tenths() > leader.tenths());
            let among = if beaten {
                " of the alternatives with enough found"
            } else {
                ""
            };
            format!(
                "{name} scores highest{among}, with {} out of 10.",
                leader.score_text()
            )
        }
        _ => {
            let why = if ranked.iter().any(|option| option.score.is_some()) {
                "too little was found: no alternative has scores for at least half of what counts"
            } else {
                "no alternative has a value that could be scored"
            };
            format!("There is no recommendation, because {why}.")
        }
    }
}

/// The line of a finished comparison: "Best: Ford Puma, 8.1 of 10. Next: Kia
/// Niro, 7.8". Alternatives with the same score share a place, and only those
/// with enough found have one.
///
/// # Arguments
/// * `comparison` - the comparison, with its scores.
#[must_use]
pub fn summary_line(comparison: &Comparison) -> String {
    let ranked = comparison.ranking();
    let place = |tied: &[&Ranked]| {
        let names: Vec<&str> = tied
            .iter()
            .map(|r| comparison.name(r.alternative))
            .collect();
        match names.as_slice() {
            [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
            names => names.concat(),
        }
    };
    let best = leaders(&ranked);
    let Some(first) = best.first() else {
        let why = if ranked.iter().any(|option| option.score.is_some()) {
            "too little was found"
        } else {
            "no value could be scored"
        };
        return format!("No recommendation: {why}");
    };
    let beaten = ranked.iter().any(|other| other.tenths() > first.tenths());
    let mut line = format!(
        "{}: {}, {} of 10",
        if beaten {
            "Best of those with enough found"
        } else {
            "Best"
        },
        place(&best),
        first.score_text()
    );
    if best.len() > 1 {
        line.push_str(" each");
    }
    let mut rest = ranked
        .iter()
        .filter(|option| option.eligible)
        .skip(best.len());
    if let Some(second) = rest.next() {
        let mut next = vec![second];
        next.extend(rest.filter(|option| is_tie(second, option)));
        line.push_str(&format!(
            ". Next: {}, {}",
            place(&next),
            second.score_text()
        ));
    }
    line
}

/// One option's score as the model gives it, loose so that one odd entry does
/// not cost the others.
#[derive(Deserialize)]
struct Scored {
    #[serde(default)]
    option: Value,
    #[serde(default)]
    score: Value,
}

/// Score every filled cell from 0 to 10, with one ask for each property that
/// sees all options side by side.
///
/// A missing cell is not sent and gets no score, whatever the model returns. A
/// property whose ask fails is unscored for every option, which lowers their
/// coverage.
///
/// # Arguments
/// * `model` - the run's model.
/// * `topic` - the prompt as typed.
/// * `plan` - the options and properties.
/// * `cells` - `cells[alternative][property]`.
///
/// # Returns
/// The scores in the shape of the plan, `scores[alternative][property]`, and
/// plain sentences for the report about what could not be scored.
///
/// # Errors
/// [`RecipeError::Cancelled`] and [`RecipeError::NoModel`] at once, and the
/// error of the first property when the asks for all of them fail.
pub async fn score_cells(
    model: &RecipeModel,
    topic: &str,
    plan: &RecipePlan,
    cells: &[Vec<Cell>],
) -> Result<(Vec<Vec<Option<u8>>>, Vec<String>), RecipeError> {
    let mut scores = vec![vec![None; plan.properties.len()]; plan.alternatives.len()];
    let mut asks = Vec::new();
    for (at, property) in plan.properties.iter().enumerate() {
        let filled: Vec<(usize, &str, &Evidence)> = plan
            .alternatives
            .iter()
            .zip(cells)
            .enumerate()
            .filter_map(|(option, (alternative, row))| {
                Some((option, alternative.name.as_str(), row.get(at)?.shown()?))
            })
            .collect();
        if !filled.is_empty() {
            asks.push(async move {
                let found = score_property(model, topic, property, &filled).await;
                (at, property, filled, found)
            });
        }
    }
    let mut notes = Vec::new();
    let (mut any, mut first_error) = (false, None);
    let mut answers = stream::iter(asks).buffered(ASKS_AT_ONCE);
    while let Some((at, property, filled, found)) = answers.next().await {
        let found = match found {
            Ok(found) => found,
            Err(e @ (RecipeError::Cancelled | RecipeError::NoModel)) => return Err(e),
            Err(e) => {
                tracing::warn!(error = %e, "research: a property was not scored");
                notes.push(format!(
                    "{} was not scored, because the model gave no usable answer. This lowers \
                     the coverage of every alternative.",
                    property.name
                ));
                first_error.get_or_insert(e);
                continue;
            }
        };
        any = true;
        let mut left_out = Vec::new();
        for (option, name, _) in filled {
            match found.iter().find(|(scored, _)| *scored == option) {
                Some((_, score)) => scores[option][at] = Some(*score),
                None => left_out.push(name),
            }
        }
        if !left_out.is_empty() {
            notes.push(format!(
                "The model gave no score on {} for {}.",
                property.name,
                left_out.join(", ")
            ));
        }
    }
    match first_error {
        Some(e) if !any => Err(e),
        _ => Ok((scores, notes)),
    }
}

/// The usable scores for one property as `(option, score)`, at least one.
async fn score_property(
    model: &RecipeModel,
    topic: &str,
    property: &Property,
    filled: &[(usize, &str, &Evidence)],
) -> Result<Vec<(usize, u8)>, RecipeError> {
    let name = clean_name(&property.name);
    let better = better(property);
    let values: Vec<String> = filled
        .iter()
        .map(|(option, name, found)| {
            format!(
                "{option}: {} - {} - \"{}\"",
                clean_name(name),
                found.value,
                found.quote_inline()
            )
        })
        .collect();
    let system = format!("You score options for a comparison. {REPLY_RULES}");
    let prompt = format!(
        "Score each numbered option at the end on one property, from 0 (as bad as it gets for \
         this purpose) to 10 (as good as it gets). Compare the values with each other: equal \
         values get equal scores, and a small difference in value is a small difference in \
         score. Go by the values given, not by what you know of the options.\n\
         Reply with a JSON list with one object for every option:\n\
         [{{\"option\": the option's number, \"score\": 0 to 10}}]\n\n\
         The property and the values:\n{}",
        fenced(&format!(
            "Compared for: {topic}\nProperty: {name} - {} ({better})\n{}",
            clean_value(&property.look_for),
            values.join("\n")
        )),
    );
    let waiting_for = format!("scoring {name}");
    let reply: Vec<Scored> = model.ask_json(&waiting_for, &system, &prompt).await?;
    // The first score for an option counts: the caller looks from the front.
    let scores: Vec<(usize, u8)> = reply
        .iter()
        .filter_map(|scored| Some((index(&scored.option)?, score(&scored.score)?)))
        .filter(|(option, _)| filled.iter().any(|(known, ..)| known == option))
        .collect();
    if scores.is_empty() {
        return Err(RecipeError::BadReply { stage: waiting_for });
    }
    Ok(scores)
}

/// Which way a property is better, as the prompts say it.
fn better(property: &Property) -> &'static str {
    match property.better {
        Better::Higher => "a higher value is better",
        Better::Lower => "a lower value is better",
        Better::Judgement => "judge which value is better",
    }
}

/// A score from 0 to 10, to the nearest whole one. Anything else is no score:
/// 85 is on another scale, so cutting it to 10 would be wrong.
fn score(value: &Value) -> Option<u8> {
    let score = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse().ok()?, // INTENTIONAL: unusable
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => return None,
    };
    (0.0..=f64::from(MAX_SCORE))
        .contains(&score)
        .then(|| score.round() as u8)
}

/// The verdict as the model gives it.
#[derive(Deserialize)]
struct Reply {
    /// Required, so that a reply in another shape is asked for again.
    reasons: Vec<ReasonReply>,
    #[serde(default)]
    best_for: Vec<Pick>,
    #[serde(default)]
    options: Vec<OptionReply>,
}

/// A reason as the model gives it.
#[derive(Deserialize)]
struct ReasonReply {
    #[serde(default)]
    alternative: Value,
    #[serde(default)]
    reason: String,
}

/// A best-for pick as the model gives it.
#[derive(Deserialize)]
struct Pick {
    #[serde(default)]
    need: String,
    #[serde(default)]
    option: Value,
}

/// The pros and cons of one option as the model gives them.
#[derive(Deserialize)]
struct OptionReply {
    #[serde(default)]
    option: Value,
    #[serde(default)]
    pros: Vec<String>,
    #[serde(default)]
    cons: Vec<String>,
}

/// Ask for the reasons, the best-for picks and the pros and cons.
///
/// The ranking is code's, and the report states it before the reasons. A
/// reason is kept only for an option at the top, and only when it cites
/// sources that exist, has numbers that are in the cells of that option, names
/// no other option and does not advise against it. Each is judged alone and
/// dropped whole. When none of them is left, a note says so.
///
/// A sentence of the other parts is dropped when it cites a source that does
/// not exist, or has a number that is not in a cell of the options it is
/// about: of those it names and the one it is for, and only on the sources it
/// cites when it cites any.
///
/// # Arguments
/// * `model` - the run's model.
/// * `comparison` - the comparison with its scores. Its verdict is not read.
///
/// # Returns
/// The verdict, with pros and cons for each option of the plan, and plain
/// sentences for the report.
///
/// # Errors
/// [`RecipeError::Cancelled`] and [`RecipeError::NoModel`].
pub async fn write_verdict(
    model: &RecipeModel,
    comparison: &Comparison,
) -> Result<(Verdict, Vec<String>), RecipeError> {
    let ranked = comparison.ranking();
    let mut verdict = Verdict {
        reasons: Vec::new(),
        best_for: Vec::new(),
        pros_cons: vec![ProsCons::default(); comparison.plan.alternatives.len()],
    };
    let facts = Facts::new(comparison);
    let system = format!("You write the conclusion of a comparison. {REPLY_RULES}");
    let prompt = format!(
        "Write the conclusion for the comparison at the end. The ranking is final, and the \
         report already states which option is at the top and its score. Use only the values \
         and sources given.\n\
         - \"reasons\": up to four reasons for the option marked top, or for each of the options \
         marked top when several share the place, and for no other option. Each reason is one \
         sentence that stands on its own and states one fact from that option's values. Do not \
         start it with \"It\", and do not mention other options or scores in it. Use an empty \
         list when no option is marked top.\n\
         - \"best_for\": up to three picks for people with another priority, from the options \
         that are not marked as having too little found.\n\
         - \"options\": for every option, up to four short pros and up to four short cons.\n\
         Cite the source of a fact as [n] inside its sentence, with n from the list of sources. \
         Write numbers as the values have them.\n\
         Reply with this JSON object:\n\
         {{\"reasons\": [{{\"alternative\": the option's number, \
         \"reason\": \"one sentence\"}}],\n \
         \"best_for\": [{{\"need\": \"what they care most about, in a few words\", \
         \"option\": the option's number}}],\n \
         \"options\": [{{\"option\": the option's number, \"pros\": [\"a sentence\"], \
         \"cons\": [\"a sentence\"]}}]}}\n\n\
         The comparison:\n{}",
        fenced(&facts.described(&ranked)),
    );
    let reply: Reply = match model
        .ask_json("writing the conclusion", &system, &prompt)
        .await
    {
        Ok(reply) => reply,
        Err(e @ (RecipeError::Cancelled | RecipeError::NoModel)) => return Err(e),
        Err(e) => {
            tracing::warn!(error = %e, "research: the verdict is the ranking only");
            let note = "The model gave no usable conclusion, so the summary only states the \
                        ranking, and there are no pros and cons.";
            return Ok((verdict, vec![note.to_string()]));
        }
    };

    let mut notes = Vec::new();
    let top: BTreeSet<usize> = leaders(&ranked).iter().map(|l| l.alternative).collect();
    verdict.reasons = reply
        .reasons
        .iter()
        .filter_map(|given| {
            let alternative = index(&given.alternative).filter(|at| top.contains(at))?;
            let text = given.reason.trim();
            let holds_up = !text.is_empty()
                && facts.holds_up(text, &[alternative])
                && Subject::new(&facts, alternative).is_supported_by(text);
            holds_up.then(|| Reason {
                alternative,
                text: text.to_string(),
            })
        })
        .take(MAX_REASONS)
        .collect();
    let gave_some = reply.reasons.iter().any(|g| !g.reason.trim().is_empty());
    if !top.is_empty() && gave_some && verdict.reasons.is_empty() {
        notes.push(
            "The model's reasons for the alternative at the top were left out, because none of \
             them held up against the values and the ranking."
                .to_string(),
        );
    }
    let eligible = |option: &usize| {
        let place = ranked.iter().find(|place| place.alternative == *option);
        place.is_some_and(|place| place.eligible)
    };
    verdict.best_for = reply
        .best_for
        .iter()
        .filter_map(|pick| {
            let alternative = index(&pick.option).filter(eligible)?;
            let need = facts.supported(&pick.need, &[alternative]).join(" ");
            (!need.is_empty()).then_some(BestFor { need, alternative })
        })
        .take(MAX_BEST_FOR)
        .collect();
    for option in &reply.options {
        let Some(at) = index(&option.option) else {
            continue;
        };
        // The first entry for an option counts.
        if let Some(entry) = verdict.pros_cons.get_mut(at)
            && *entry == ProsCons::default()
        {
            let supported = |texts: &[String]| -> Vec<String> {
                texts
                    .iter()
                    .map(|text| facts.supported(text, &[at]).join(" "))
                    .filter(|text| !text.is_empty())
                    .collect()
            };
            *entry = ProsCons {
                pros: supported(&option.pros),
                cons: supported(&option.cons),
            };
        }
    }
    Ok((verdict, notes))
}

/// What a sentence of the verdict can rest on.
struct Facts<'a> {
    comparison: &'a Comparison,
    names: Vec<&'a str>,
    sources: Vec<&'a Evidence>,
}

impl<'a> Facts<'a> {
    fn new(comparison: &'a Comparison) -> Self {
        let options = &comparison.plan.alternatives;
        Self {
            comparison,
            names: options.iter().map(|option| option.name.as_str()).collect(),
            sources: comparison.sources(),
        }
    }

    /// The options `text` names, by index.
    fn named(&self, text: &str) -> BTreeSet<usize> {
        named_in(text, &self.names)
    }

    /// The number of a page in the References Index; 0 when it is not there.
    fn number(&self, found: &Evidence) -> usize {
        let place = self.sources.iter().position(|s| s.url == found.url);
        place.map_or(0, |place| place + 1)
    }

    /// The cells of an option that have a value, each with its property.
    fn cells(&self, option: usize) -> impl Iterator<Item = (&'a Property, Vec<&'a Evidence>)> {
        let comparison = self.comparison;
        let properties = comparison.plan.properties.iter().enumerate();
        properties.filter_map(move |(at, property)| {
            let groups = comparison.cell(option, at)?.shown_groups();
            (!groups.is_empty()).then(|| (property, groups.into_iter().flatten().collect()))
        })
    }

    /// The sentences of `text` that hold up, for text about `owners`.
    fn supported<'t>(&self, text: &'t str, owners: &[usize]) -> Vec<&'t str> {
        let mut kept = sentences(text);
        kept.retain(|sentence| self.holds_up(sentence, owners));
        kept
    }

    /// Whether a sentence about `owners` cites only sources that exist and has
    /// only numbers that are in the cells it can rest on.
    fn holds_up(&self, sentence: &str, owners: &[usize]) -> bool {
        let (cited, words) = citations(sentence);
        if !cited.iter().all(|n| (1..=self.sources.len()).contains(n)) {
            return false;
        }
        let mut about = self.named(sentence);
        about.extend(owners);
        let mut backing: Vec<&str> = Vec::new();
        for (property, found) in about.iter().flat_map(|option| self.cells(*option)) {
            backing.push(&property.name);
            for found in found {
                if cited.is_empty() || cited.contains(&self.number(found)) {
                    backing.extend([found.value.as_str(), found.quote.as_str()]);
                }
            }
        }
        // An option can go by the end of its name, "Edge 60": that is no number
        // to look for.
        let short = owners.iter().filter_map(|owner| self.names.get(*owner));
        let short = short.flat_map(|name| name_ends(name));
        let names: Vec<&str> = self.names.iter().copied().chain(short).collect();
        numbers_backed(&words, &backing, &names)
    }

    /// The comparison as the prompt gives it: the ranking, every filled cell
    /// with its source numbers, and the sources.
    fn described(&self, ranked: &[Ranked]) -> String {
        let plan = &self.comparison.plan;
        let top = leaders(ranked);
        let mut lines = vec![
            format!("Topic: {}", self.comparison.topic),
            format!("Each option is one: {}", clean_name(&plan.item_kind)),
            "Ranking, best first:".to_string(),
        ];
        for place in ranked {
            let mark = if top.contains(&place) {
                ", top"
            } else if place.eligible {
                ""
            } else {
                ", too little found"
            };
            lines.push(format!(
                "option {}: {} - score {}, coverage {}{mark}",
                place.alternative,
                clean_name(self.comparison.name(place.alternative)),
                place.score_text(),
                place.coverage_text(),
            ));
        }
        lines.push("Properties:".to_string());
        for property in &plan.properties {
            lines.push(format!(
                "{} (importance {} of 5): {} ({})",
                clean_name(&property.name),
                property.weight,
                clean_value(&property.look_for),
                better(property)
            ));
        }
        lines.push("Values:".to_string());
        for (option, name) in self.names.iter().enumerate() {
            lines.push(format!("option {option}: {}", clean_name(name)));
            for (property, found) in self.cells(option) {
                let values: Vec<String> = found
                    .iter()
                    .map(|found| format!("{} [{}]", found.value, self.number(found)))
                    .collect();
                lines.push(format!(
                    "  {}: {}",
                    clean_name(&property.name),
                    values.join("; ")
                ));
            }
        }
        lines.push("Sources:".to_string());
        for (at, source) in self.sources.iter().enumerate() {
            lines.push(format!(
                "[{}] {} - {}",
                at + 1,
                source.title,
                clean_value(&source.site)
            ));
        }
        lines.join("\n")
    }
}

/// The option a reason is for, and what tells the others from it.
struct Subject<'a> {
    /// The name of the option.
    name: &'a str,
    /// All names: that of the option, then those of every other one, also of
    /// the ones that were seen or taken off the list.
    names: Vec<&'a str>,
    /// Words that stand for another option: "Niro", "ZS", "CX-30".
    other_words: Vec<&'a str>,
    /// Ends of the names of other options, of more than one word: "Model 3".
    other_ends: Vec<&'a str>,
}

impl<'a> Subject<'a> {
    /// The option at `alternative` of the plan, which must be there.
    fn new(facts: &Facts<'a>, alternative: usize) -> Self {
        let comparison = facts.comparison;
        let plan = &comparison.plan;
        let name = comparison.name(alternative);
        let others: Vec<&Alternative> = plan
            .alternatives
            .iter()
            .chain(&plan.also_seen)
            .chain(&comparison.excluded)
            // One that was put back on the list is there twice.
            .filter(|other| name_key(&other.name) != name_key(name))
            .collect();
        // Values only: a quote can be about another option as well.
        let values: Vec<&str> = facts
            .cells(alternative)
            .flat_map(|(_, found)| found)
            .map(|found| found.value.as_str())
            .collect();
        // A value can name another option ("Integrations: Microsoft Teams"), so
        // only a word like "5G" is taken from it.
        let in_a_value = |word: &str| {
            word.contains(|c: char| c.is_ascii_digit())
                && word.contains(char::is_alphabetic)
                && values
                    .iter()
                    .any(|value| !written_spans(value, word).is_empty())
        };
        let common = |option: &Alternative, word: &str| {
            names_in(name, word)
                || in_a_value(word)
                || plan.properties.iter().any(|p| names_in(&p.name, word))
                // The topic names the user's own options, so a word of theirs
                // being there does not make it a common one.
                || (!option.yours && names_in(&comparison.topic, word))
        };
        Self {
            name,
            names: std::iter::once(name)
                .chain(others.iter().map(|other| other.name.as_str()))
                .collect(),
            other_words: others
                .iter()
                .flat_map(|other| name_words(&other.name).map(move |word| (other, word)))
                .filter(|(other, word)| !common(other, word))
                .map(|(_, word)| word)
                .collect(),
            other_ends: others
                .iter()
                .flat_map(|other| name_ends(&other.name))
                .filter(|end| end.contains(char::is_whitespace) && !names_in(name, end))
                .collect(),
        }
    }

    /// Whether `reason` can be one for this option: it names no other option
    /// and does not advise against this one.
    fn is_supported_by(&self, reason: &str) -> bool {
        !self.names_other(reason) && !self.advises_against(reason)
    }

    /// Whether `text` names another option, in full, by the end of its name or
    /// by a word of it.
    fn names_other(&self, text: &str) -> bool {
        named_in(text, &self.names).iter().any(|at| *at > 0)
            || self
                .other_ends
                .iter()
                .any(|end| !written_spans(text, end).is_empty())
            || sentences(text).iter().any(|sentence| {
                let mut words = self.other_words.iter();
                words.any(|word| {
                    written_spans(sentence, word).iter().any(|span| {
                        // The first word of a sentence has a capital anyway,
                        // so only what follows it tells: "ZS", "EV6", "iPhone",
                        // or this option after it: "Niro beats the Puma".
                        let marked = |c: char| c.is_uppercase() || c.is_ascii_digit();
                        !opens(sentence, span.start)
                            || sentence[span.clone()].chars().skip(1).any(marked)
                            || !self.own_spans(&sentence[span.end..]).is_empty()
                    })
                })
            })
    }

    /// Where `text` names this option, in full or by a word of its name.
    fn own_spans(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        let mut spans = name_spans(text, self.name);
        spans.extend(name_words(self.name).flat_map(|word| written_spans(text, word)));
        spans
    }

    /// Whether `text` tells the reader not to choose this option: "do not",
    /// "never" or "avoid" with a verb of choosing right after it, or "avoid",
    /// "instead of" or "rather than" with the name of the option after it.
    ///
    /// It knows these phrases only: "is not the one to buy" passes.
    fn advises_against(&self, text: &str) -> bool {
        let written: Vec<&str> = text.split_whitespace().collect();
        let words: Vec<String> = written
            .iter()
            .map(|word| word.to_lowercase().replace('\u{2019}', "'"))
            .map(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_string()
            })
            .collect();
        let word = |at: usize| words.get(at).map_or("", String::as_str);
        let to_choose = |at| matches!(word(at), "buy" | "choose" | "pick" | "get" | "consider");
        let choosing = |at| {
            matches!(
                word(at),
                "buying" | "choosing" | "picking" | "getting" | "considering"
            )
        };
        let this_option = |at: usize| {
            let at = at + usize::from(matches!(word(at), "the" | "a" | "an"));
            let rest = written.get(at..).unwrap_or_default().join(" ");
            let mut named = self.own_spans(&rest).into_iter();
            named.any(|span| opens(&rest, span.start))
        };
        (0..words.len()).any(|at| match (word(at), word(at + 1)) {
            ("do", "not") => to_choose(at + 2),
            ("don't" | "never", _) => to_choose(at + 1),
            ("avoid", _) => to_choose(at + 1) || choosing(at + 1) || this_option(at + 1),
            ("instead", "of") | ("rather", "than") => this_option(at + 2),
            _ => false,
        })
    }
}

/// The words of a name that can stand for it: those with a capital or a digit,
/// also short ones, "ZS" and "CX-30". A number alone is none, because "60" is
/// in many a sentence that is not about an "Edge 60": where it is not in the
/// cells of the option, the check of the numbers finds it.
fn name_words(name: &str) -> impl Iterator<Item = &str> {
    name.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#')))
        .filter(|word| {
            word.contains(char::is_alphabetic)
                && word.contains(|c: char| c.is_uppercase() || c.is_ascii_digit())
                && !FUNCTION_WORDS.contains(&word.to_lowercase().as_str())
        })
}

/// The ends of a name that start at a later word of it and have a letter:
/// "Edge 60" of "Motorola Edge 60", but not "60".
fn name_ends(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices(char::is_whitespace)
        .map(|(at, _)| name[at..].trim_start())
        .filter(|end| end.contains(char::is_alphabetic))
}

/// Where `text` holds `word` in the case it is written in, or in capitals.
fn written_spans(text: &str, word: &str) -> Vec<std::ops::Range<usize>> {
    let bare = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    let capitals = word.to_uppercase();
    let forms = [bare(word), bare(&capitals)];
    let mut spans = name_spans(text, word);
    // A name of two letters is found in its own case only.
    spans.extend(name_spans(text, &capitals));
    spans.retain(|span| forms.contains(&bare(&text[span.clone()])));
    spans
}

/// Whether no word of `text` is before `at`.
fn opens(text: &str, at: usize) -> bool {
    !text[..at].contains(char::is_alphanumeric)
}

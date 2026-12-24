//! What differs between two runs of a comparison.
//!
//! [`comparison_changes`] is a pure function of the two finished comparisons.
//! [`ComparisonChanges::markdown`] lists the result for `CHANGES-<date>.md`.
//!
//! Options and properties are the same when their [`name_key`] is, so their
//! order in the plan does not matter. A score is an opinion of the model that
//! moves a little with each run: only an order that turned round counts.
//!
//! Depends on [`crate::recipe::evidence`] for how values are compared.

use std::collections::HashSet;

use super::score::{Comparison, Ranked, is_tie};
use super::{Cell, name_key};
use crate::recipe::evidence::same_value;
use crate::recipe::markdown::{page_text, put};

/// A cell that shows another value than before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellChange {
    /// The option's name.
    pub option: String,
    /// The property's name.
    pub property: String,
    /// The value shown before; `None` when none was found.
    pub before: Option<String>,
    /// The value shown now; `None` when none was found.
    pub after: Option<String>,
}

/// The names of all options in the order of the ranking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankingChange {
    /// The order before.
    pub before: Vec<String>,
    /// The order now.
    pub after: Vec<String>,
}

/// The differences between two comparisons.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComparisonChanges {
    /// Options that were not compared before.
    pub added: Vec<String>,
    /// Options that are no longer compared.
    pub removed: Vec<String>,
    /// Values of the options that are in both.
    pub cells: Vec<CellChange>,
    /// The ranking, when two options that are in both changed places.
    pub ranking: Option<RankingChange>,
}

/// What differs between `older` and `newer`.
///
/// # Arguments
/// * `older` - the comparison before; `None` when there was none, which makes
///   every option an added one.
/// * `newer` - the comparison now.
#[must_use]
pub fn comparison_changes(older: Option<&Comparison>, newer: &Comparison) -> ComparisonChanges {
    let now = options(newer);
    let Some(older) = older else {
        let added = now.iter().map(|(_, at)| newer.name(*at).to_string());
        return ComparisonChanges {
            added: added.collect(),
            ..ComparisonChanges::default()
        };
    };
    let then = options(older);
    // The options in both, as the index before and the index now.
    let mut both = Vec::new();
    let mut changes = ComparisonChanges::default();
    for (key, at) in &now {
        match index_of(&then, key) {
            Some(before) => both.push((before, *at)),
            None => changes.added.push(newer.name(*at).to_string()),
        }
    }
    let gone = then.iter().filter(|(key, _)| index_of(&now, key).is_none());
    changes.removed = gone.map(|(_, at)| older.name(*at).to_string()).collect();
    changes.cells = changed_cells(older, newer, &both);
    changes.ranking = changed_ranking(older, newer, &both);
    changes
}

/// Names by their key, each once, with their index.
type Keyed = Vec<(String, usize)>;

fn keyed<'a>(names: impl Iterator<Item = &'a String>) -> Keyed {
    let mut seen = HashSet::new();
    names
        .enumerate()
        .map(|(at, name)| (name_key(name), at))
        .filter(|(key, _)| seen.insert(key.clone()))
        .collect()
}

fn options(comparison: &Comparison) -> Keyed {
    keyed(comparison.plan.alternatives.iter().map(|o| &o.name))
}

fn index_of(names: &Keyed, key: &str) -> Option<usize> {
    names.iter().find(|(k, _)| k == key).map(|(_, at)| *at)
}

/// The cells of the options in `both` that show another value, by option.
fn changed_cells(
    older: &Comparison,
    newer: &Comparison,
    both: &[(usize, usize)],
) -> Vec<CellChange> {
    let then = keyed(older.plan.properties.iter().map(|p| &p.name));
    let now = keyed(newer.plan.properties.iter().map(|p| &p.name));
    // Each property's name, and its index before and now.
    let mut properties = Vec::new();
    for (key, at) in &now {
        let name = &newer.plan.properties[*at].name;
        properties.push((name, index_of(&then, key), Some(*at)));
    }
    for (key, at) in &then {
        if index_of(&now, key).is_none() {
            properties.push((&older.plan.properties[*at].name, Some(*at), None));
        }
    }
    let mut cells = Vec::new();
    for (option_then, option_now) in both {
        for (property, then, now) in &properties {
            let before = then.and_then(|at| shown(older.cell(*option_then, at)));
            let after = now.and_then(|at| shown(newer.cell(*option_now, at)));
            let same = match (before, after) {
                (None, None) => true,
                (Some(before), Some(after)) => same_value(before, after),
                (Some(_), None) | (None, Some(_)) => false,
            };
            if !same {
                cells.push(CellChange {
                    option: newer.name(*option_now).to_string(),
                    property: (*property).clone(),
                    before: before.map(str::to_string),
                    after: after.map(str::to_string),
                });
            }
        }
    }
    cells
}

/// The value a cell shows. One with nothing to compare, which a file edited by
/// hand can have, counts as none.
fn shown(cell: Option<&Cell>) -> Option<&str> {
    let value = cell?.shown()?.value.as_str();
    same_value(value, value).then_some(value)
}

/// Both rankings, when one of two options in `both` was before the other and is
/// now after it. Options that share a place in both are in no order.
fn changed_ranking(
    older: &Comparison,
    newer: &Comparison,
    both: &[(usize, usize)],
) -> Option<RankingChange> {
    let (then, now) = (older.ranking(), newer.ranking());
    let place = |ranking: &[Ranked], option: usize| {
        ranking
            .iter()
            .position(|ranked| ranked.alternative == option)
    };
    let places: Vec<(usize, usize)> = both
        .iter()
        .filter_map(|(before, after)| Some((place(&then, *before)?, place(&now, *after)?)))
        .collect();
    let level = |a: &Ranked, b: &Ranked| is_tie(a, b) || (a.score.is_none() && b.score.is_none());
    let turned = places.iter().any(|(a_then, a_now)| {
        places.iter().any(|(b_then, b_now)| {
            a_then < b_then
                && a_now > b_now
                && !(level(&then[*a_then], &then[*b_then]) && level(&now[*a_now], &now[*b_now]))
        })
    });
    let names = |comparison: &Comparison, ranking: &[Ranked]| {
        let names = ranking.iter().map(|r| comparison.name(r.alternative));
        names.map(str::to_string).collect()
    };
    turned.then(|| RankingChange {
        before: names(older, &then),
        after: names(newer, &now),
    })
}

impl ComparisonChanges {
    /// How many things changed; a new ranking counts as one.
    #[must_use]
    pub fn count(&self) -> usize {
        self.added.len()
            + self.removed.len()
            + self.cells.len()
            + usize::from(self.ranking.is_some())
    }

    /// The changes of item `name` as Markdown. No text of a page or the user is
    /// anything but text in it, as in the report.
    ///
    /// # Arguments
    /// * `name` - the item, for the heading.
    /// * `cloak` - `--url-cloak`: show addresses defanged.
    #[must_use]
    pub fn markdown(&self, name: &str, cloak: bool) -> String {
        let text = |text: &str| page_text(text, cloak);
        let mut out = format!("# Changes in {name}\n");
        if self.count() == 0 {
            out.push_str("\nNo value, alternative or ranking changed.\n");
        }
        if !self.added.is_empty() || !self.removed.is_empty() {
            out.push_str("\n## Alternatives\n\n");
        }
        for (tag, options) in [("new", &self.added), ("removed", &self.removed)] {
            for option in options {
                put(&mut out, format_args!("- **{tag}**: {}\n", text(option)));
            }
        }
        if !self.cells.is_empty() {
            out.push_str("\n## Values\n\n");
        }
        for cell in &self.cells {
            let what = match (&cell.before, &cell.after) {
                (Some(before), Some(after)) => format!("from {} to {}", text(before), text(after)),
                (None, Some(after)) => format!("now {}, not found before", text(after)),
                (Some(before), None) => format!("not found this time, was {}", text(before)),
                (None, None) => continue,
            };
            let (option, property) = (text(&cell.option), text(&cell.property));
            put(
                &mut out,
                format_args!("- **{option}**, {property}: {what}\n"),
            );
        }
        if let Some(ranking) = &self.ranking {
            let list = |names: &[String]| {
                let names: Vec<String> = names.iter().map(|name| text(name)).collect();
                names.join(", ")
            };
            put(
                &mut out,
                format_args!(
                    "\n## Ranking\n\n- **before**: {}\n- **now**: {}\n",
                    list(&ranking.before),
                    list(&ranking.after)
                ),
            );
        }
        out
    }
}

//! Automatic placement of a workflow's steps for drawing.
//!
//! Positions are in points, x to the right and y down. A file need not be valid:
//! every step gets a position. Depends only on [`crate::model`].

use std::collections::BTreeMap;

use crate::model::Workflow;

/// Horizontal distance between columns, in points.
pub const COLUMN: f64 = 240.0;
/// Vertical distance between rows, in points.
pub const ROW: f64 = 120.0;

/// Width and height of a step's card, in points. Closer cards cover each other.
pub const CARD: [f64; 2] = [176.0, 72.0];

/// Largest saved coordinate, either way, that is still honoured.
const SAVED_LIMIT: f64 = 1_000_000.0;

/// Position of every step, by step id.
///
/// `workflow` is any parsed file. A usable position in its `layout` is returned
/// as is; one that is not finite or beyond +/-1,000,000 counts as unsaved. Every
/// other step goes in the column given by the longest path of links to it, in the
/// first row there that keeps it clear of the steps already placed.
pub fn layout(workflow: &Workflow) -> BTreeMap<String, [f64; 2]> {
    let order = workflow.step_order();
    let rank: BTreeMap<&str, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();

    // One pass in order: a step's column is final before its links are followed.
    // Links that point backwards in the order (cycles) are skipped.
    let mut columns: BTreeMap<&str, u32> = BTreeMap::new();
    for &id in &order {
        let next = columns.get(id).copied().unwrap_or(0) + 1;
        for (from, to) in workflow.edges() {
            if from == id && rank.get(to) > rank.get(id) {
                let column = columns.entry(to).or_insert(0);
                *column = (*column).max(next);
            }
        }
    }

    // All saved positions go first so no arranged step can land on one.
    let mut placed: BTreeMap<String, [f64; 2]> = workflow
        .layout
        .iter()
        .filter(|(id, at)| {
            workflow.steps.contains_key(*id)
                && at.iter().all(|v| v.is_finite() && v.abs() <= SAVED_LIMIT)
        })
        .map(|(id, at)| (id.clone(), *at))
        .collect();

    for id in order {
        if placed.contains_key(id) {
            continue;
        }
        let x = f64::from(columns.get(id).copied().unwrap_or(0)) * COLUMN;
        let mut y = 0.0;
        while placed
            .values()
            .any(|at| (at[0] - x).abs() < COLUMN && (at[1] - y).abs() < ROW)
        {
            y += ROW;
        }
        placed.insert(id.to_string(), [x, y]);
    }
    placed
}

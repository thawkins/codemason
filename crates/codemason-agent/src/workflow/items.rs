//! The items of a For each step while a run advances.
//!
//! [`ItemStep`] says which item is next; the runner starts, stores and stops them
//! as it does with steps. Dependencies: `codemason-workflow` (the list and the
//! result), `codemason-storage` (the stored items).

use std::collections::VecDeque;

use anyhow::{Context, anyhow};
use codemason_storage::{WorkflowPartRow, WorkflowPartStatus};
use codemason_workflow::Exit;
use codemason_workflow::items::{ItemResult, item_text, results_json};
use serde_json::Value;

use super::steps::{CommandItem, StepResult};

/// A For each step that is running.
pub(super) struct ItemStep {
    pub(super) attempt: u32,
    /// The items that have not started, in the order of the list.
    waiting: VecDeque<CommandItem>,
    running: u32,
    /// Most items at once.
    parallel: u32,
}

impl ItemStep {
    /// A step whose new list is `items`.
    pub(super) fn new(attempt: u32, parallel: Option<u32>, items: &[Value]) -> Self {
        let waiting = (1..).zip(items).map(|(number, item)| CommandItem {
            number,
            text: item_text(item),
        });
        Self {
            attempt,
            waiting: waiting.collect(),
            running: 0,
            parallel: parallel.unwrap_or(1).max(1),
        }
    }

    /// A step that goes on after an interruption, with what is left of `parts`.
    ///
    /// # Errors
    ///
    /// When a stored item cannot be read.
    pub(super) fn resumed(
        attempt: u32,
        parallel: Option<u32>,
        parts: &[WorkflowPartRow],
    ) -> anyhow::Result<Self> {
        let waiting = parts
            .iter()
            .filter(|part| part.status == WorkflowPartStatus::Pending)
            .map(|part| {
                Ok(CommandItem {
                    number: part.number,
                    text: item_text(&stored_item(part)?),
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            waiting,
            ..Self::new(attempt, parallel, &[])
        })
    }

    /// Whether the step itself lets another item start.
    pub(super) fn has_next(&self) -> bool {
        self.running < self.parallel && !self.waiting.is_empty()
    }

    /// Take the next item, which counts as running until [`Self::ended`].
    pub(super) fn next(&mut self) -> Option<CommandItem> {
        if !self.has_next() {
            return None;
        }
        self.running += 1;
        self.waiting.pop_front()
    }

    /// An item ended.
    pub(super) fn ended(&mut self) {
        self.running = self.running.saturating_sub(1);
    }

    /// Whether every item has ended.
    pub(super) fn is_over(&self) -> bool {
        self.running == 0 && self.waiting.is_empty()
    }
}

/// The result of a step whose `parts` have all finished, by number.
///
/// # Errors
///
/// When a stored part cannot be read or has not finished.
pub(super) fn result(parts: Vec<WorkflowPartRow>) -> anyhow::Result<StepResult> {
    let mut failed = 0;
    let mut first_reason = None;
    let total = parts.len();
    let mut results = Vec::with_capacity(total);
    for part in parts {
        let item = stored_item(&part)?;
        let exit = part
            .exit
            .as_deref()
            .and_then(Exit::parse)
            .ok_or_else(|| anyhow!("item {} has no known exit", part.number))?;
        if exit != Exit::Done {
            failed += 1;
            let reason = part.reason.unwrap_or_else(|| exit.as_str().to_string());
            first_reason.get_or_insert_with(|| format!("item {}: {reason}", part.number));
        }
        results.push(ItemResult {
            item,
            exit,
            output: part.output.unwrap_or_default(),
        });
    }
    Ok(StepResult {
        exit: if failed == 0 {
            Exit::Done
        } else {
            Exit::Failed
        },
        output: results_json(results)?,
        reason: first_reason.map(|first| format!("{failed} of {total} items failed; {first}")),
    })
}

fn stored_item(part: &WorkflowPartRow) -> anyhow::Result<Value> {
    serde_json::from_str(&part.item)
        .with_context(|| format!("cannot read the stored item {}", part.number))
}

//! The items of a For each step in the details of a run: a list with the state of
//! each and why it failed, and below it the selected one with its session and what it
//! wrote.
//!
//! A list has up to 500 items, so only the rows in view are drawn, and the output of
//! an item is read when a person selects it.
//!
//! Dependencies: `egui`, `codemason-app-core` for the items.

use codemason_app_core::workflow_pane::{ItemKey, ItemText, ItemView, StepState};
use codemason_storage::WorkflowStepRow;

use super::{
    Chosen, OPEN_SESSION, Request, StepList, look, pane_button, plain_text, takes_keyboard,
};
use crate::material::button::ButtonKind;
use crate::material::step_card::{ROW_HEIGHT, StepCard};
use crate::material::strip::{Weight, line, paragraph};
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// Shown until the output of the selected item is read.
pub const READING_OUTPUT: &str = "Reading the output...";

/// The most rows of the list before it scrolls.
const LIST_ROWS: usize = 8;

/// The items of `attempt`, if it has any, and the selected one of them.
pub(super) fn items(
    ui: &mut egui::Ui,
    palette: &Palette,
    chosen: &Chosen<'_>,
    attempt: &WorkflowStepRow,
    request: &mut Option<Request>,
) {
    let step = chosen.step;
    let items = step.items_of(attempt.attempt);
    if items.is_empty() {
        return;
    }
    let is_latest = step.attempts.last().map(|it| it.attempt) == Some(attempt.attempt);
    let label = if is_latest {
        format!("Items of {}", step.id)
    } else {
        format!("Items of attempt {}", attempt.attempt)
    };
    let supporting = rgb(palette.m3.on_surface_variant);
    paragraph(ui, &label, text_size::SMALL, supporting);
    let picked = chosen.item.as_ref();
    let picked = picked
        .filter(|it| step.id == it.step)
        .filter(|it| it.attempt == attempt.attempt);
    let at = picked.and_then(|it| items.iter().position(|item| item.row.number == it.number));
    let rows = items.iter().enumerate();
    let list = StepList {
        id: ui.scope_id().with("items"),
        label: &label,
        shown: &chosen.run.report.run.id,
        rows: rows
            .map(|(index, item)| row_of(item, at == Some(index)))
            .collect(),
        at,
        first_is_apart: false,
        only_in_view: true,
        height: ROW_HEIGHT * items.len().min(LIST_ROWS) as f32,
    };
    let (response, to) = list.show(ui, palette);
    takes_keyboard(ui, &response);
    if let Some(item) = to.and_then(|to| items.get(to)) {
        *request = Some(Request::SelectItem(ItemKey {
            step: step.id.clone(),
            attempt: attempt.attempt,
            number: item.row.number,
        }));
    }
    if let Some(item) = at.and_then(|at| items.get(at)) {
        // A press belongs to the item that is drawn, never to one drawn later.
        ui.push_id(("item", item.row.number), |ui| {
            selected(ui, palette, chosen, item, request);
        });
    }
}

/// `item` as a row of the list.
fn row_of(item: &ItemView, selected: bool) -> StepCard<'_> {
    let (icon, tone) = look(item.state);
    StepCard {
        title: &item.title,
        kind: "",
        state: item.state.as_str(),
        icon,
        tone,
        selected,
    }
}

/// Everything about the selected item.
fn selected(
    ui: &mut egui::Ui,
    palette: &Palette,
    chosen: &Chosen<'_>,
    item: &ItemView,
    request: &mut Option<Request>,
) {
    let row = &item.row;
    let heading = format!("Item {}, {}", row.number, item.state.as_str());
    let ink = rgb(palette.m3.on_surface);
    line(ui, palette, &heading, text_size::BODY, ink, Weight::Strong);
    if let Some(session) = &row.session_id {
        let label = format!("{OPEN_SESSION} of item {}", row.number);
        if pane_button(ui, palette, ButtonKind::Tonal, None, &label).clicked() {
            *request = Some(Request::OpenSession(session.clone()));
        }
    }
    let has_session = row.session_id.is_some();
    plain_text(ui, palette, "item", "Item", &item.text, false);
    if let Some(reason) = row.reason.as_deref().filter(|text| !text.is_empty()) {
        plain_text(ui, palette, "item_reason", "Reason", reason, has_session);
    }
    match (&chosen.output, item.state) {
        (ItemText::Text(output), _) if !output.is_empty() => {
            plain_text(ui, palette, "item_output", "Output", output, has_session);
        }
        (ItemText::NotRead, StepState::Finished(_)) => {
            let supporting = rgb(palette.m3.on_surface_variant);
            paragraph(ui, READING_OUTPUT, text_size::BODY, supporting);
        }
        (ItemText::NotRead | ItemText::Nothing | ItemText::Text(_), _) => {}
    }
}

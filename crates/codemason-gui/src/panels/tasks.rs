//! The Tasks panel (the Tasks pane): the session's task list.
//!
//! app-core keeps the rows (`session.tasks_cache_rows`, refreshed by
//! `App::refresh_tasks_cache` only when a task event marked it dirty, and
//! forced dirty when `Alt+I` shows the panel). This panel draws them as one
//! Material card per task, the one being worked on first ([`draw_order`]:
//! active, blocked, to do, done), under a pinned `2 of 5 done` line:
//!
//! - the task's state as a [badge](crate::material::badge) at the card's left
//!   edge (`To do`, `Active`, `Done`, `Blocked`), so every card says what state
//!   it is in at a fixed place rather than in a column of padded words;
//! - the task's number (`#3`, its place in the order the tasks were created) at
//!   the right edge of that same line, before its owner when it has one, so a
//!   long owner name is what gets cut. The stored id is a UUID, which nobody can match by eye;
//! - the task's title as the card's headline, in the window's bold body type
//!   (muted once the task is done);
//! - under it, the active form of a task in progress (`-> <active form>`) and
//!   a red `Blocked by #3 <title>, ...` line naming each dependency that is
//!   still open (`codemason_storage::compute_task_dag`).
//!
//! A title or a fact too wide for the pane is cut with an ellipsis and gives
//! its whole text back on hover. The cards are drawn by
//! [`item_card`](super::item_card), so the pane and the Memory pane style their
//! rows the same way.
//!
//! The list opens at its top, where the active task is, and follows app-core's
//! `tasks_scroll_offset` (Ctrl+PageUp/PageDown, lines from the top). It is drawn in the Material
//! side-sheet frame ([`sheet_frame`]), so it is inset from the pane's edges
//! instead of running into them. With no rows it says what the panel will hold
//! ([`EMPTY_TEXT`], [`EMPTY_HINT`]) instead.
//!
//! Dependencies: `codemason-app-core`, `codemason-storage` (the DAG) and
//! `egui`.

use std::collections::HashMap;
use std::hash::BuildHasher;

use codemason_app_core::app::App;
use codemason_storage::{TaskDerived, TaskRow};
use egui::Role;

use super::item_card::{self, Card, CardLine, LineTone, Metrics};
use super::rows::label_panel;
use crate::material::badge::BadgeTone;
use crate::material::sheet::sheet_frame;
use crate::material::strip;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible label of the task list.
pub const TASKS_LABEL: &str = "Tasks";

/// Shown while the session has no tasks.
pub const EMPTY_TEXT: &str = "No tasks yet";

/// The line under [`EMPTY_TEXT`]: what will fill the panel.
pub const EMPTY_HINT: &str = "The agent lists its plan here.";

/// The Tasks pane's dock tab title: the pane name and the number of tasks in
/// the list, e.g. `Tasks (4)`.
///
/// The count is the cached rows' length, the same rows the panel draws, so the
/// title never reads storage of its own: `App::refresh_tasks_cache` fills them
/// when the cache is dirty, and the title refreshes it first exactly as the
/// panel body does, so a tab drawn while another tab is in front is current.
///
/// # Arguments
///
/// * `app` - the App whose task cache is counted.
///
/// # Returns
///
/// The tab title.
pub fn tab_title(app: &mut App) -> String {
    app.refresh_tasks_cache();
    format!("{TASKS_LABEL} ({})", app.session.tasks_cache_rows.len())
}

/// The scroll area's id salt.
const SCROLL_ID: &str = "tasks_rows";

/// The state badge's label and tone for a task with `status` that is, or is
/// not, blocked by an open dependency.
///
/// A blocked task reports `Blocked` whatever its own status says: the state the
/// reader can act on is that it cannot start yet.
///
/// # Arguments
///
/// * `status` - the task's stored status, lower-cased (the panel lower-cases it
///   once, and reads the same value for its own checks).
/// * `blocked` - whether a dependency of the task is still open.
///
/// # Returns
///
/// The badge's label and the tone it is drawn in.
fn status_presentation(status: &str, blocked: bool) -> (String, BadgeTone) {
    if blocked {
        return ("Blocked".to_string(), BadgeTone::Error);
    }
    match status {
        "pending" => ("To do".to_string(), BadgeTone::Neutral),
        "in_progress" => ("Active".to_string(), BadgeTone::Primary),
        "completed" | "done" => ("Done".to_string(), BadgeTone::Success),
        other => (capitalised(other), BadgeTone::Neutral),
    }
}

/// `word` with its first letter in upper case and its underscores as spaces
/// (`a_while` -> `A while`), for a status this panel does not know.
fn capitalised(word: &str) -> String {
    let spaced = word.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// Whether the lower-cased `status` is a finished one.
fn is_done(status: &str) -> bool {
    matches!(status, "completed" | "done")
}

/// The order the panel lists `rows` in, as indices into it: the active tasks,
/// then the blocked ones, then the ones still to do, then the finished ones.
/// Tasks of one kind keep the order they were created in.
///
/// # Arguments
///
/// * `rows` - the session's tasks, in creation order.
/// * `dag` - which of them are blocked (`compute_task_dag`).
///
/// # Returns
///
/// Every index of `rows`, once.
#[must_use]
pub fn draw_order<S: BuildHasher>(
    rows: &[TaskRow],
    dag: &HashMap<String, TaskDerived, S>,
) -> Vec<usize> {
    let rank = |row: &TaskRow| {
        let status = row.status.to_lowercase();
        if status == "in_progress" {
            0
        } else if dag.get(&row.id).is_some_and(|node| node.is_blocked) {
            1
        } else if is_done(&status) {
            3
        } else {
            2
        }
    };
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&index| rank(&rows[index]));
    order
}

/// The dependencies of `row` that are still open, as the card names them:
/// `#3 Fix the parser, #4 Update the docs`.
///
/// A finished dependency no longer holds the task up, so it is left out. One
/// that is not in the list keeps its stored id: the DAG counts it as open.
///
/// # Arguments
///
/// * `rows` - the session's tasks, in creation order.
/// * `row` - the blocked task.
///
/// # Returns
///
/// The open dependencies, joined.
#[must_use]
pub fn open_blockers(rows: &[TaskRow], row: &TaskRow) -> String {
    let named: Vec<String> = row
        .blocked_by
        .iter()
        .filter_map(|id| match rows.iter().position(|other| other.id == *id) {
            Some(index) if is_done(&rows[index].status.to_lowercase()) => None,
            Some(index) => Some(format!("#{} {}", index + 1, rows[index].title.trim())),
            None => Some(id.clone()),
        })
        .collect();
    named.join(", ")
}

/// Draw the Tasks panel into `ui`, refreshing app-core's task cache first when
/// it is dirty, inside [`sheet_frame`]'s padding.
///
/// # Arguments
///
/// * `ui` - the Tasks pane's body.
/// * `app` - the App whose task rows are drawn.
/// * `palette` - the colours to draw with.
pub fn tasks_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    app.refresh_tasks_cache();
    let rows = &app.session.tasks_cache_rows;
    let dag = codemason_storage::compute_task_dag(rows);
    let metrics = Metrics::new(ui.ctx());
    let m3 = &palette.m3;
    let content = rgb(m3.on_surface);
    let variant = rgb(m3.on_surface_variant);
    let order = draw_order(rows, &dag);
    let done = rows
        .iter()
        .filter(|row| is_done(&row.status.to_lowercase()))
        .count();
    // One scroll position, not two: app-core's offset is pushed into the area
    // only when a key moved it, and where the area settles is written back, so
    // the next Ctrl+PageDown goes on from where the wheel left off.
    let offset_id = egui::Id::unique("codemason_tasks_scroll_offset");
    let offset = app.tasks_scroll_offset;
    let pushed = ui.ctx().data(|d| d.get_temp::<u16>(offset_id));
    let output = sheet_frame(palette)
        .show(ui, |ui| {
            if !rows.is_empty() {
                strip::line(
                    ui,
                    palette,
                    &format!("{done} of {} done", rows.len()),
                    text_size::SMALL,
                    variant,
                    strip::Weight::Strong,
                );
                ui.add_space(space::XS);
            }
            let mut scroll = item_card::scroll_area(SCROLL_ID);
            if pushed != Some(offset) {
                scroll = scroll.vertical_scroll_offset(f32::from(offset) * metrics.line());
            }
            scroll.show(ui, |ui| {
                if rows.is_empty() {
                    item_card::empty_state(ui, palette, EMPTY_TEXT, EMPTY_HINT);
                    return;
                }
                for &index in &order {
                    let row = &rows[index];
                    let blocked = dag.get(&row.id).is_some_and(|node| node.is_blocked);
                    let status = row.status.to_lowercase();
                    let (word, tone) = status_presentation(&status, blocked);
                    let mut lines = Vec::new();
                    if status == "in_progress"
                        && let Some(active) =
                            row.active_form.as_deref().filter(|form| !form.is_empty())
                    {
                        lines.push(CardLine::new(
                            format!("-> {active}"),
                            LineTone::Accent(m3.primary),
                        ));
                    }
                    if blocked {
                        lines.push(CardLine::new(
                            format!("Blocked by {}", open_blockers(rows, row)),
                            LineTone::Error,
                        ));
                    }
                    let number = index + 1;
                    let trailing = match row.owner.as_deref().filter(|owner| !owner.is_empty()) {
                        Some(owner) => format!("#{number} - {owner}"),
                        None => format!("#{number}"),
                    };
                    item_card::card(
                        ui,
                        palette,
                        &metrics,
                        &Card {
                            badge: (&word, tone),
                            trailing: &trailing,
                            headline: Some(row.title.trim()),
                            headline_colour: if is_done(&status) { variant } else { content },
                            body: None,
                            lines: &lines,
                            selected: false,
                            clickable: false,
                        },
                    );
                }
            })
        })
        .inner;
    let settled = (output.state.clamped_offset().y / metrics.line()).round() as u16;
    app.tasks_scroll_offset = settled;
    ui.ctx().data_mut(|d| d.insert_temp(offset_id, settled));
    label_panel(ui, output.inner_rect, "tasks_list", Role::List, TASKS_LABEL);
}

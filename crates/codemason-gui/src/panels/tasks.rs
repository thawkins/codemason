//! The Tasks panel (the Tasks pane): the session's task list.
//!
//! app-core keeps the rows (`session.tasks_cache_rows`, refreshed by
//! `App::refresh_tasks_cache` only when a task event marked it dirty, and
//! forced dirty when `Alt+I` shows the panel). This panel draws them as one
//! Material card per task in the order app-core read them:
//!
//! - the task's state as a [badge](crate::material::badge) at the card's left
//!   edge (`To do`, `Active`, `Done`, `Blocked`), so every card says what state
//!   it is in at a fixed place rather than in a column of padded words;
//! - the owner at the right edge of that same line, when it has one;
//! - the task's title as the card's headline, in the window's bold body type
//!   (muted once the task is done);
//! - under it, the active form of a task in progress (`-> <active form>`) and
//!   a red `Blocked by #id, ...` line when a dependency is still open
//!   (`codemason_storage::compute_task_dag`).
//!
//! A title or a fact too wide for the pane is cut with an ellipsis and gives
//! its whole text back on hover. The cards are drawn by
//! [`item_card`](super::item_card), so the pane and the Memory pane style their
//! rows the same way.
//!
//! The list follows app-core's `tasks_scroll_offset` (Ctrl+PageUp/PageDown) and
//! sticks to its newest card as tasks arrive. It is drawn in the Material
//! side-sheet frame ([`sheet_frame`]), so it is inset from the pane's edges
//! instead of running into them. With no rows it says what the panel will hold
//! ([`EMPTY_TEXT`], [`EMPTY_HINT`]) instead.
//!
//! Dependencies: `codemason-app-core`, `codemason-storage` (the DAG) and
//! `egui`.

use codemason_app_core::app::App;
use egui::Role;

use super::item_card::{self, Card, CardLine, LineTone, Metrics};
use super::rows::{Follow, label_panel};
use crate::material::badge::BadgeTone;
use crate::material::sheet::sheet_frame;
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
    let follow = Follow::FromBottom(app.tasks_scroll_offset);
    let rect = sheet_frame(palette)
        .show(ui, |ui| {
            let mut scroll = item_card::scroll_area(SCROLL_ID).stick_to_bottom(true);
            if let Some(target) = item_card::follow_offset(ui, SCROLL_ID, follow, metrics.line()) {
                scroll = scroll.vertical_scroll_offset(target);
            }
            scroll
                .show(ui, |ui| {
                    if rows.is_empty() {
                        item_card::empty_state(ui, palette, EMPTY_TEXT, EMPTY_HINT);
                        return;
                    }
                    for row in rows {
                        let blocked = dag.get(&row.id).is_some_and(|node| node.is_blocked);
                        let status = row.status.to_lowercase();
                        let (word, tone) = status_presentation(&status, blocked);
                        let done = matches!(status.as_str(), "completed" | "done");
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
                            let deps: Vec<String> =
                                row.blocked_by.iter().map(|id| format!("#{id}")).collect();
                            lines.push(CardLine::new(
                                format!("Blocked by {}", deps.join(", ")),
                                LineTone::Error,
                            ));
                        }
                        let owner = row
                            .owner
                            .as_deref()
                            .filter(|owner| !owner.is_empty())
                            .unwrap_or_default();
                        item_card::card(
                            ui,
                            palette,
                            &metrics,
                            &Card {
                                badge: (&word, tone),
                                trailing: owner,
                                headline: Some(row.title.trim()),
                                headline_colour: if done { variant } else { content },
                                body: None,
                                lines: &lines,
                                selected: false,
                                clickable: false,
                            },
                        );
                    }
                })
                .inner_rect
        })
        .inner;
    label_panel(ui, rect, "tasks_list", Role::List, TASKS_LABEL);
}

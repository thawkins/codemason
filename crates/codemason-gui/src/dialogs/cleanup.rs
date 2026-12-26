//! The Cleanup dialog: one tab per kind of leftover - session worktrees, swarm
//! folders, team folders - each listing its entries with a checkbox and a Force
//! checkbox, and a Delete that removes the ticked ones.
//!
//! The Agent tab's **Cleanup** ([`crate::ribbon`]) opens it ([`open`]);
//! [`show`] draws a Material dialog whose [`crate::material::tabs::primary_tabs`]
//! row lists what [`App::cleanup_inventory`] found, a checkbox per entry (ticked
//! to remove it), Select all / Select none for the active tab, and a Cancel and
//! a Delete. Every tab lists what is still held as well as what is free: a row a
//! live session uses, one with uncommitted changes, a team folder a manager
//! drives, one an open session holds, and one whose roster is still live each say
//! why in their second line and are kept unless Force ([`FORCE_LABEL`]) is
//! ticked, which is the only way to remove them ([`App::cleanup_selected_with`]).
//!
//! Force is one checkbox, drawn on every tab with the sentence that applies to
//! it, because Delete removes every ticked entry of every tab in one pass: it is
//! the single answer to "remove these even though something still holds them",
//! and it is in view on whichever tab the destructive row is ticked on.
//!
//! Delete closes the dialog and hands the shell the ticked entries and the
//! Force state as values ([`CleanupChoice`]), never as command text: the shell
//! then starts a pass ([`App::cleanup_run`]) that removes one entry per frame,
//! so the progress modal
//! ([`crate::dialogs::cleanup_progress`]) says what is being removed and the
//! completion modal reports what was removed and what was kept. Cancel, Esc or
//! a click outside closes it and removes nothing. While it is open the shell
//! sends no keys or menu commands to the App ([`is_open`]), so typing and
//! clicks go to the dialog.
//!
//! Whether it is open, what it listed, which rows are ticked, which tab is
//! active and whether Force is ticked are GUI state (egui memory), not App
//! state: the inventory is re-read when the dialog opens, so a folder removed
//! elsewhere is never listed stale.
//!
//! Dependencies: `egui`, `codemason-app-core` (the inventory), and this crate's
//! Material components and palette.

use codemason_app_core::app::App;
use codemason_app_core::app::cleanup::{CleanupEntry, CleanupKind, WorktreeLink};
use egui::Id;

use crate::dialogs::material_modal_response;
use crate::icons::Icon;
use crate::material::button::{ButtonKind, button};
use crate::material::checkbox::{Tone, checkbox_row, checkbox_row_toned};
use crate::material::dialog::dialog_actions;
use crate::material::tabs::primary_tabs;
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const CLEANUP_TITLE: &str = "Cleanup";

/// The button that removes the ticked entries.
pub const DELETE_CLEANUP: &str = "Delete";

/// The button that closes the dialog without removing anything.
pub const CANCEL_CLEANUP: &str = "Cancel";

/// The button that ticks every entry of the active tab.
pub const SELECT_ALL: &str = "Select all";

/// The button that ticks none of the active tab's entries.
pub const SELECT_NONE: &str = "Select none";

/// The Force checkbox, on every tab: it removes an entry something still holds.
pub const FORCE_LABEL: &str = "Force";

/// What the Force checkbox warns about under its label on the worktree tab.
pub const FORCE_SUPPORTING: &str =
    "Remove even when a live session uses it, discarding its uncommitted changes";

/// What the Force checkbox warns about under its label on the swarm and team
/// tabs: the guards a team folder has, which are not a worktree's.
pub const FORCE_TEAM_SUPPORTING: &str =
    "Remove even when a manager drives it, a session has it open or a teammate is live";

/// What the dialog says when there is nothing to clean up.
pub const NOTHING_TO_CLEAN: &str =
    "Nothing unused: no stale worktree, swarm folder or team folder was found.";

/// What the dialog says when the scan could not read a group, so an empty list
/// is not a clean tree.
pub const SCAN_INCOMPLETE: &str = "The scan could not read everything:";

/// [`SCAN_INCOMPLETE`] followed by one `- <problem>` line per group the scan
/// could not read.
fn incomplete_text(problems: &[String]) -> String {
    let mut text = String::from(SCAN_INCOMPLETE);
    for problem in problems {
        text.push_str("\n- ");
        text.push_str(problem);
    }
    text
}

/// What the dialog says when the inventory is not empty but a tab holds
/// nothing.
const EMPTY_TAB: [&str; 3] = [
    "No session worktree was found.",
    "No swarm folder was found.",
    "No team folder was found.",
];

/// The hint under the actions.
const HINT: &str = "Ticked items are removed from disk; an item still in use is kept and reported. \
                    Force removes it even so. Esc cancels.";

/// The headings the dialog lists, in tab order, each with its kind.
const SECTIONS: [CleanupKind; 3] = [CleanupKind::Worktree, CleanupKind::Swarm, CleanupKind::Team];

/// Width of the dialog, in points.
const WIDTH: f32 = 620.0;

/// The inventory as the dialog holds it: the entries, which are ticked, which
/// tab is active, and whether Force is ticked.
#[derive(Debug, Clone, Default)]
struct CleanupState {
    /// What the scan found, in the order it lists them.
    entries: Vec<CleanupEntry>,
    /// Whether each entry is ticked, in step with `entries`.
    checked: Vec<bool>,
    /// What the scan could not read, one line per group. Non-empty means the
    /// empty inventory is not "nothing unused" but "nothing could be looked at".
    problems: Vec<String>,
    /// Index into [`SECTIONS`] of the active tab.
    tab: usize,
    /// Whether the Force checkbox is ticked.
    force: bool,
}

/// What the person decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupChoice {
    /// The entries that were ticked when Delete was chosen.
    pub entries: Vec<CleanupEntry>,
    /// Whether the Force checkbox was ticked, so a protected entry among
    /// `entries` is removed instead of kept.
    pub force: bool,
}

/// The egui memory slot of the inventory; present while the dialog is open.
fn state_id() -> Id {
    Id::unique("codemason_cleanup")
}

/// Open the Cleanup dialog, scanning for what can be removed.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose storage and open sessions the scan reads.
pub fn open(ctx: &egui::Context, app: &App) {
    let (entries, problems) = app.cleanup_inventory();
    open_with_problems(ctx, entries, problems);
}

/// Open the Cleanup dialog on an inventory the caller already has, rather than
/// scanning again.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `entries` - the rows to list, unticked.
#[doc(hidden)]
pub fn open_with(ctx: &egui::Context, entries: Vec<CleanupEntry>) {
    open_with_problems(ctx, entries, Vec::new());
}

/// [`open_with`] with the groups the scan could not read, so an inventory that
/// is empty because nothing could be looked at says so instead of "nothing
/// unused".
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `entries` - the rows to list, unticked.
/// * `problems` - one line per group the scan could not read.
#[doc(hidden)]
pub fn open_with_problems(ctx: &egui::Context, entries: Vec<CleanupEntry>, problems: Vec<String>) {
    let checked = vec![false; entries.len()];
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            CleanupState {
                entries,
                checked,
                problems,
                // The worktree tab is first, and Force starts off: a dialog that
                // opened with the guard already dropped would remove a live
                // checkout on a stray Delete.
                tab: 0,
                force: false,
            },
        );
    });
}

/// Whether the Cleanup dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<CleanupState>(state_id()))
        .is_some()
}

/// Close the dialog without removing anything.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<CleanupState>(state_id()));
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// The ticked entries when Delete was chosen (the dialog is then closed), else
/// `None`. Delete with nothing ticked is disabled and does nothing.
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<CleanupChoice> {
    let mut state = ctx.data(|d| d.get_temp::<CleanupState>(state_id()))?;
    let mut delete = false;
    let mut close = false;
    let mut select_all = false;
    let mut select_none = false;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_cleanup_modal",
        CLEANUP_TITLE,
        WIDTH,
        |ui| {
            if state.entries.is_empty() {
                // An empty list only means "nothing unused" when the scan could
                // read every group. Otherwise it found nothing because it could
                // not look, and saying "nothing unused" would be a false clean -
                // so an unreadable scan is reported in the error role, as it is
                // under a partial list.
                if state.problems.is_empty() {
                    crate::material::dialog::dialog_body(ui, palette, NOTHING_TO_CLEAN);
                } else {
                    let text = incomplete_text(&state.problems);
                    crate::material::dialog::dialog_error(ui, palette, &text);
                    ui.add_space(space::LG);
                }
                dialog_actions(ui, |ui| {
                    close = button(ui, palette, ButtonKind::Text, None, CANCEL_CLEANUP).clicked();
                });
                ui.add_space(space::MD);
                crate::dialogs::material_hint(ui, palette, HINT);
                return;
            }
            // One tab per kind, each carrying how many items it holds, so the
            // worktree tab can be read on its own rather than under two lists
            // the person is not looking at.
            let labels: Vec<String> = SECTIONS
                .iter()
                .map(|kind| {
                    let count = state
                        .entries
                        .iter()
                        .filter(|entry| entry.kind == *kind)
                        .count();
                    if count == 0 {
                        kind.section().to_string()
                    } else {
                        format!("{} ({count})", kind.section())
                    }
                })
                .collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            primary_tabs(ui, palette, &labels, &mut state.tab);
            ui.add_space(space::SM);
            let kind = SECTIONS.get(state.tab).copied().unwrap_or(SECTIONS[0]);
            let rows: Vec<usize> = state
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.kind == kind)
                .map(|(index, _)| index)
                .collect();
            if rows.is_empty() {
                let empty = SECTIONS
                    .iter()
                    .position(|section| *section == kind)
                    .and_then(|index| EMPTY_TAB.get(index))
                    .copied()
                    .unwrap_or_default();
                ui.label(
                    egui::RichText::new(empty)
                        .size(crate::metrics::text_size::BODY)
                        .color(crate::palette::rgb(palette.m3.on_surface_variant)),
                );
            }
            for index in &rows {
                let Some(entry) = state.entries.get(*index) else {
                    continue;
                };
                let label = entry.label.clone();
                // The second line says what the row is, and why a protected one
                // is kept: a worktree no session owns says so outright, because
                // that is the row a person is looking for.
                let supporting = match (entry.link, &entry.protection) {
                    (Some(WorktreeLink::Orphan), Some(reason)) => {
                        format!("{} - no session on record; {reason}", entry.path.display())
                    }
                    (Some(WorktreeLink::Orphan), None) => {
                        format!("{} - no session on record", entry.path.display())
                    }
                    (_, Some(reason)) => format!("{} - {reason}", entry.path.display()),
                    (_, None) => entry.path.display().to_string(),
                };
                // A worktree a session owns is drawn as the warning it is; one
                // nothing owns is drawn as the row that is safe to clear.
                let tone = match entry.link {
                    Some(WorktreeLink::Session) => Tone::Negative,
                    Some(WorktreeLink::Orphan) => Tone::Positive,
                    None => Tone::Neutral,
                };
                let checked = state.checked.get(*index).copied().unwrap_or(false);
                let clicked = if tone == Tone::Neutral {
                    checkbox_row(ui, palette, checked, &label, &supporting).clicked()
                } else {
                    checkbox_row_toned(ui, palette, checked, &label, &supporting, tone).clicked()
                };
                if clicked && let Some(slot) = state.checked.get_mut(*index) {
                    *slot = !checked;
                }
            }
            ui.add_space(space::SM);
            let ticked = |index: usize| state.checked.get(index).copied().unwrap_or(false);
            let any_in_tab = rows.iter().copied().any(ticked);
            let all_in_tab = !rows.is_empty() && rows.iter().copied().all(ticked);
            // Both on one row: two 40-point buttons stacked would push the
            // list and the action row apart.
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(!all_in_tab, |ui| {
                        button(ui, palette, ButtonKind::Text, None, SELECT_ALL)
                    })
                    .inner
                    .clicked()
                {
                    select_all = true;
                }
                if ui
                    .add_enabled_ui(any_in_tab, |ui| {
                        button(ui, palette, ButtonKind::Text, None, SELECT_NONE)
                    })
                    .inner
                    .clicked()
                {
                    select_none = true;
                }
            });
            // One Force state, drawn on every tab: it is the answer to "remove
            // these even though something still holds them", and Delete removes
            // the ticked rows of every tab at once, so a per-tab flag would be a
            // narrower promise than the Delete it arms. The sentence under it
            // names the guards of the tab being looked at.
            ui.add_space(space::SM);
            let supporting = if kind == CleanupKind::Worktree {
                FORCE_SUPPORTING
            } else {
                FORCE_TEAM_SUPPORTING
            };
            if checkbox_row(ui, palette, state.force, FORCE_LABEL, supporting).clicked() {
                state.force = !state.force;
            }
            // A group that could not be read must say so above the action it
            // arms, or an incomplete scan reads as a complete one.
            if !state.problems.is_empty() {
                let text = incomplete_text(&state.problems);
                crate::material::dialog::dialog_error(ui, &palette, &text);
            }
            ui.add_space(space::LG);
            let any = state.checked.iter().any(|checked| *checked);
            dialog_actions(ui, |ui| {
                delete = ui
                    .add_enabled_ui(any, |ui| {
                        button(
                            ui,
                            palette,
                            ButtonKind::Filled,
                            Some(Icon::Delete),
                            DELETE_CLEANUP,
                        )
                    })
                    .inner
                    .clicked();
                if button(ui, palette, ButtonKind::Text, None, CANCEL_CLEANUP).clicked() {
                    close = true;
                }
            });
            ui.add_space(space::MD);
            crate::dialogs::material_hint(ui, palette, HINT);
        },
    );
    // Esc or a click outside cancels too.
    if modal.should_close() {
        close = true;
    }
    if close || delete {
        ctx.data_mut(|d| d.remove::<CleanupState>(state_id()));
        if !delete {
            return None;
        }
        let entries: Vec<CleanupEntry> = state
            .entries
            .iter()
            .zip(&state.checked)
            .filter(|(_, checked)| **checked)
            .map(|(entry, _)| entry.clone())
            .collect();
        return Some(CleanupChoice {
            entries,
            force: state.force,
        });
    }
    // Select all / none act on the active tab, so ticking on one tab never
    // reaches into a list the person cannot see.
    if select_all || select_none {
        let kind = SECTIONS.get(state.tab).copied().unwrap_or(SECTIONS[0]);
        for (index, entry) in state.entries.iter().enumerate() {
            if entry.kind == kind
                && let Some(slot) = state.checked.get_mut(index)
            {
                *slot = select_all;
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}

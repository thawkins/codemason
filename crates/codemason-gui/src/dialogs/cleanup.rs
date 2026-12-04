//! The Cleanup dialog: unused worktrees, swarm folders and team folders, each
//! with a checkbox, and a Delete that removes the ticked ones.
//!
//! The Agent tab's **Cleanup** ([`crate::ribbon`]) opens it ([`open`]);
//! [`show`] draws a Material dialog listing what [`App::cleanup_entries`]
//! found under three headings, a checkbox per entry (ticked to remove it),
//! Select all / Select none, and a Cancel and a Delete.
//!
//! Delete closes the dialog and hands the shell the ticked entries as values
//! ([`CleanupChoice`]), never as command text: the shell then awaits
//! [`App::cleanup_selected`] and reports the result
//! ([`App::report_cleanup`]). Cancel, Esc or a click outside closes it and
//! removes nothing. While it is open the shell sends no keys or menu commands
//! to the App ([`is_open`]), so typing and clicks go to the dialog.
//!
//! Whether it is open, what it listed and which rows are ticked are GUI state
//! (egui memory), not App state: the inventory is re-read when the dialog
//! opens, so a folder removed elsewhere is never listed stale.
//!
//! Dependencies: `egui`, `codemason-app-core` (the inventory), and this crate's
//! Material components and palette.

use codemason_app_core::app::App;
use codemason_app_core::app::cleanup::{CleanupEntry, CleanupKind};
use egui::Id;

use crate::dialogs::material_modal_response;
use crate::icons::Icon;
use crate::material::button::{ButtonKind, button};
use crate::material::checkbox::checkbox_row;
use crate::material::dialog::dialog_actions;
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const CLEANUP_TITLE: &str = "Cleanup";

/// The button that removes the ticked entries.
pub const DELETE_CLEANUP: &str = "Delete";

/// The button that closes the dialog without removing anything.
pub const CANCEL_CLEANUP: &str = "Cancel";

/// The button that ticks every entry.
pub const SELECT_ALL: &str = "Select all";

/// The button that ticks none.
pub const SELECT_NONE: &str = "Select none";

/// What the dialog says when there is nothing to clean up.
pub const NOTHING_TO_CLEAN: &str =
    "Nothing unused: no stale worktree, swarm folder or team folder was found.";

/// What the dialog says when the scan could not read a group, so an empty list
/// is not a clean tree.
pub const SCAN_INCOMPLETE: &str = "The scan could not read everything:";

/// The headings the dialog lists, in order, each with its kind.
const SECTIONS: [CleanupKind; 3] = [CleanupKind::Worktree, CleanupKind::Swarm, CleanupKind::Team];

/// Width of the dialog, in points.
const WIDTH: f32 = 620.0;

/// The inventory as the dialog holds it: the entries, and which are ticked.
#[derive(Debug, Clone, Default)]
struct CleanupState {
    /// What the scan found, in the order it lists them.
    entries: Vec<CleanupEntry>,
    /// Whether each entry is ticked, in step with `entries`.
    checked: Vec<bool>,
    /// What the scan could not read, one line per group. Non-empty means the
    /// empty inventory is not "nothing unused" but "nothing could be looked at".
    problems: Vec<String>,
}

/// What the person decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupChoice {
    /// The entries that were ticked when Delete was chosen.
    pub entries: Vec<CleanupEntry>,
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
    let (entries, problems) = app.cleanup_scan();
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
                // not look, and saying "nothing unused" would be a false clean.
                let text = if state.problems.is_empty() {
                    NOTHING_TO_CLEAN.to_string()
                } else {
                    let mut text = String::from(SCAN_INCOMPLETE);
                    for problem in &state.problems {
                        text.push_str("\n- ");
                        text.push_str(problem);
                    }
                    text
                };
                ui.label(
                    egui::RichText::new(text)
                        .size(crate::metrics::text_size::BODY)
                        .color(crate::palette::rgb(palette.m3.on_surface_variant)),
                );
                ui.add_space(space::LG);
                dialog_actions(ui, |ui| {
                    close = button(ui, palette, ButtonKind::Text, None, CANCEL_CLEANUP).clicked();
                });
                return;
            }
            for kind in SECTIONS {
                let rows: Vec<usize> = state
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| entry.kind == kind)
                    .map(|(index, _)| index)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                ui.label(
                    egui::RichText::new(format!("{} ({})", kind.section(), rows.len()))
                        .size(crate::metrics::text_size::SMALL)
                        .color(crate::palette::rgb(palette.m3.on_surface_variant)),
                );
                for index in rows {
                    let Some(entry) = state.entries.get(index) else {
                        continue;
                    };
                    let label = entry.label.clone();
                    let supporting = entry.path.display().to_string();
                    let checked = state.checked.get(index).copied().unwrap_or(false);
                    if checkbox_row(ui, palette, checked, &label, &supporting).clicked()
                        && let Some(slot) = state.checked.get_mut(index)
                    {
                        *slot = !checked;
                    }
                }
                ui.add_space(space::SM);
            }
            let any = state.checked.iter().any(|c| *c);
            let all = !state.checked.is_empty() && state.checked.iter().all(|c| *c);
            if ui
                .add_enabled_ui(!all, |ui| {
                    button(ui, palette, ButtonKind::Text, None, SELECT_ALL)
                })
                .inner
                .clicked()
            {
                select_all = true;
            }
            if ui
                .add_enabled_ui(any, |ui| {
                    button(ui, palette, ButtonKind::Text, None, SELECT_NONE)
                })
                .inner
                .clicked()
            {
                select_none = true;
            }
            ui.add_space(space::LG);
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
            // The list is only part of the tree when a group could not be read:
            // say so, or an incomplete scan reads as a complete one.
            if !state.problems.is_empty() {
                let mut text = String::from(SCAN_INCOMPLETE);
                for problem in &state.problems {
                    text.push_str("\n- ");
                    text.push_str(problem);
                }
                ui.label(
                    egui::RichText::new(text)
                        .size(crate::metrics::text_size::SMALL)
                        .color(crate::palette::rgb(palette.m3.error)),
                );
                ui.add_space(space::MD);
            }
            crate::dialogs::material_hint(
                ui,
                palette,
                "Ticked items are removed from disk; an item still in use is kept and reported. \
                 Esc cancels.",
            );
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
        return Some(CleanupChoice { entries });
    }
    if select_all {
        state.checked = vec![true; state.entries.len()];
    } else if select_none {
        state.checked = vec![false; state.entries.len()];
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}

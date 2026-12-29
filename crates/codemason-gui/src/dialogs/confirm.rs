//! The confirmation dialogs: the post-loop rollback offer, team force-cleanup,
//! the router configuration save, the single-button notice, the `/db prune`
//! confirmation, the destructive row-action confirmation of the Agents, Teams
//! and Sessions panels, the Memory panel's delete confirmation, the
//! `/memory clear` confirmation, and the full-memory view the Memory panel
//! opens.
//!
//! A plan awaiting review is **not** one of these: it is drawn as an inline
//! widget in the transcript of the session that produced it
//! ([`crate::panels::plan_widget`]), so it never covers the transcript it
//! belongs to and never takes a window-scope key.
//!
//! Each is a small app-core state with keys only (`input.rs`): Enter
//! confirms and Esc cancels, and the `/db prune` dialog moves between Yes and
//! No with Left/Right/Tab. The TUI draws no dialog for the rollback offer;
//! here it gets one, with the same keys. The keys reach the App through the
//! router, and each button sends the key presses that make the same choice, so
//! the App's own arm acts.
//!
//! The row-action, memory-clear and `/db prune` dialogs select No when they
//! open (app-core's default), so a stray Enter performs nothing; Left, Right
//! and Tab move between Yes and No. The memory delete confirms with Enter and
//! cancels with Esc, as in the TUI.
//!
//! The rollback offer and force-cleanup answer something the agent (or a
//! loop) is waiting on. Each is one `Option` slot that app-core takes before
//! it acts (`ConfirmRollback`, `ConfirmForceCleanup` and their cancels in
//! `input_handler.rs`), so the answer clears it locally at once and a second
//! Enter or click finds nothing to answer; no queue sits behind it.
//!
//! Each is a Material dialog: the title is its headline, its text is
//! `dialog_body`, and its answers are one right-aligned action row with the
//! confirming action filled and rightmost and the cancelling one a text
//! button. A Yes/No choice stays app-core's: app-core's cursor decides what
//! Enter does, so the row still moves the choice to the button pressed
//! (Right) before it sends Enter, and a hint names the selected option.
//!
//! The second click of a double click answers none of the questions here that
//! destroy something: the first one was for what was there before.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::{App, ProjectContents, RowAction};
use codemason_app_core::input_event::{Key, KeyInput};

use super::{
    Headline, action_row, answer_guard, is_multiple_click, material_actions, material_hint,
    material_modal, material_modal_closable, material_modal_framed, plain, question_actions,
};
use crate::material::button::ButtonKind;
use crate::material::dialog::dialog_body;
use crate::material::list::{DENSE_HEIGHT, dense_detail_item, dense_group_heading};
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the rollback offer.
pub const ROLLBACK_TITLE: &str = "Roll back the loop's changes?";

/// Title of the second question, before a rollback undoes the changes of others.
pub const OVERWRITE_TITLE: &str = "Overwrite changes from the pause?";

/// The button that rolls back although that undoes them.
pub const OVERWRITE: &str = "Overwrite";

/// The room the memory view's metadata lines, buttons and hint take, in
/// points, beside its scrolling content.
const MEMORY_VIEW_CHROME: f32 = 300.0;

/// The button that rolls the workspace back (Enter).
pub const ROLL_BACK: &str = "Roll back";

/// The button that keeps the loop's changes (Esc).
pub const KEEP_CHANGES: &str = "Keep changes";

/// Title of the force-cleanup confirmation (the TUI's heading).
pub const FORCE_CLEANUP_TITLE: &str = "Force-cleanup Confirmation";

/// The button that confirms a confirmation dialog (Enter).
pub const CONFIRM: &str = "Confirm";

/// The button that cancels a confirmation dialog (Esc).
pub const CANCEL: &str = "Cancel";

/// Title of the router save confirmation (the TUI's heading).
pub const ROUTER_SAVE_TITLE: &str = "Save Router Configuration";

/// Width of the router save confirmation's content, in points.
const ROUTER_SAVE_WIDTH: f32 = 400.0;

/// The button that saves the router configuration (Enter).
pub const SAVE: &str = "Save";

/// The notice dialog's only button (Enter).
pub const NOTICE_OK: &str = "OK";

/// The `/db prune` dialog's confirming button: it deletes messages.
pub const PRUNE_DELETE: &str = "Delete";

/// The `/memory clear` dialog's confirming button: it clears this project's
/// memory.
pub const MEMORY_CLEAR_ACTION: &str = "Clear memory";

/// The `/compact prune --all` dialog's confirming button: it deletes every
/// compaction summary.
pub const COMPACT_DELETE: &str = "Delete all";

/// The `Clear the input queue?` dialog's confirming button: it empties the
/// queue.
pub const QUEUE_CLEAR_ACTION: &str = "Clear queue";

/// Title of the `/db prune` confirmation for a window of `days` days (the
/// TUI's title).
///
/// # Arguments
///
/// * `days` - the retention window the armed prune applies.
///
/// # Returns
///
/// The dialog title.
#[must_use]
pub fn db_prune_title(days: u32) -> String {
    let unit = if days == 1 { "day" } else { "days" };
    format!("Delete messages older than {days} {unit}?")
}

/// Title of the `/compact prune --all` confirmation.
pub const COMPACT_PRUNE_TITLE: &str = "Delete every compaction summary?";

/// Enter and Esc as the TUI names them in these dialogs.
const ENTER: KeyInput = plain(Key::Enter);

/// The body line of a destructive confirmation whose headline asks the
/// question: the same sentence, so every irreversible answer reads alike.
const IRREVERSIBLE: &str = "This cannot be undone.";
/// See [`ENTER`].
const ESC: KeyInput = plain(Key::Esc);

/// Width of a confirmation's content, in points.
const WIDTH: f32 = 440.0;

/// Draw the post-loop rollback offer (`App::session.pending_rollback`).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose rollback offer is read.
///
/// # Returns
///
/// `true` while the offer is open.
pub fn show_rollback(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(offer) = app.session.pending_rollback.as_ref() else {
        return false;
    };
    let palette = crate::palette::palette_for(app, ctx);
    if let Some(is_selected) = offer.overwrite {
        show_overwrite(ctx, &palette, &offer.changed_while_paused, is_selected);
        return true;
    }
    material_modal(
        ctx,
        &palette,
        "codemason_rollback_dialog",
        ROLLBACK_TITLE,
        WIDTH,
        |ui| {
            dialog_body(
                ui,
                &palette,
                &format!(
                    "The loop ended ({}) after {} iteration(s).",
                    offer.status, offer.iterations
                ),
            );
            if !offer.diffstat.is_empty() {
                ui.label(offer.diffstat.as_str());
                ui.add_space(space::MD);
            }
            egui::ScrollArea::vertical()
                .id_salt("rollback_files")
                .max_height(super::body_height(ctx, 0.4, super::DIALOG_CHROME))
                .show(ui, |ui| {
                    for file in &offer.files {
                        ui.monospace(file.as_str());
                    }
                });
            ui.add_space(space::LG);
            question_actions(ui, &palette, &[(ROLL_BACK, ENTER), (KEEP_CHANGES, ESC)]);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                "Enter rolls back to the pre-loop snapshot  Esc keeps the changes",
            );
        },
    );
    true
}

/// Draw the second question of the rollback offer.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
/// * `files` - what changed while the loop was paused.
/// * `is_selected` - whether the App's cursor is on [`OVERWRITE`].
fn show_overwrite(ctx: &egui::Context, palette: &Palette, files: &[String], is_selected: bool) {
    material_modal(
        ctx,
        palette,
        "codemason_overwrite_dialog",
        OVERWRITE_TITLE,
        WIDTH,
        |ui| {
            dialog_body(
                ui,
                palette,
                "These files changed, or may have changed, while the loop was paused. Rolling \
                 back puts their contents from before the loop back. What you have not \
                 committed in them is lost.",
            );
            egui::ScrollArea::vertical()
                .id_salt("overwrite_files")
                .max_height(super::body_height(ctx, 0.4, super::DIALOG_CHROME))
                .show(ui, |ui| {
                    for file in files {
                        ui.monospace(file.as_str());
                    }
                });
            ui.add_space(space::LG);
            yes_no_actions(ui, palette, OVERWRITE, is_selected);
            ui.add_space(space::LG);
            material_hint(
                ui,
                palette,
                &format!("Left/Right move  Enter on {OVERWRITE} rolls back  Esc goes back"),
            );
        },
    );
}

/// Draw the team force-cleanup confirmation
/// (`App::session.pending_forcecleanup`).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose pending force-cleanup is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_force_cleanup(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(pending) = app.session.pending_forcecleanup.as_ref() else {
        return false;
    };
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_forcecleanup_dialog",
        FORCE_CLEANUP_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &format!("Team: {}", pending.team_name));
            if !pending.active_members.is_empty() {
                ui.label("Active teammates:");
                for member in &pending.active_members {
                    ui.monospace(format!("  - {member}"));
                }
            }
            ui.add_space(space::LG);
            question_actions(ui, &palette, &[(CONFIRM, ENTER), (CANCEL, ESC)]);
            ui.add_space(space::LG);
            material_hint(ui, &palette, "Enter confirm  Esc cancel");
        },
    );
    true
}

/// Draw the router configuration save confirmation
/// (`App::pending_router_save`).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose router draft is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_router_save(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(draft) = app.pending_router_save.as_ref() else {
        return false;
    };
    let total: usize = draft.tiers.values().map(|t| t.models.len()).sum();
    let palette = crate::palette::palette_for(app, ctx);
    super::material_modal(
        ctx,
        &palette,
        "codemason_router_save_dialog",
        ROUTER_SAVE_TITLE,
        ROUTER_SAVE_WIDTH,
        |ui| {
            crate::material::dialog::dialog_body(
                ui,
                &palette,
                &format!(
                    "This replaces the Model Router cluster in codemason.json with \
                     {total} tier {}.",
                    if total == 1 { "entry" } else { "entries" }
                ),
            );
            super::material_actions(ui, &palette, &[(SAVE, ENTER), (CANCEL, ESC)], true);
            ui.add_space(crate::metrics::space::LG);
            super::material_hint(ui, &palette, "Enter save  Esc cancel");
        },
    );
    true
}

/// Draw the single-button notice (`App::notice_open`, with its title,
/// message and detail).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose notice is read.
///
/// # Returns
///
/// `true` while the notice is open.
pub fn show_notice(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.notice_open {
        return false;
    }
    // The App keeps the TUI's border padding around the title.
    let title = app.notice_title.trim();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_notice_dialog",
        title,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &app.notice_message);
            if let Some(detail) = app.notice_detail.as_deref() {
                // A stack trace or log scrolls on its own, so OK stays in view.
                egui::ScrollArea::both()
                    .id_salt("notice_detail")
                    .max_height(super::body_height(ctx, 0.5, super::DIALOG_CHROME))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.monospace(detail);
                    });
            }
            ui.add_space(space::LG);
            material_actions(ui, &palette, &[(NOTICE_OK, ENTER)], true);
            ui.add_space(space::LG);
            material_hint(ui, &palette, "Enter or Esc closes");
        },
    );
    true
}

/// Draw the `/db prune` confirmation (`App::db_prune_confirm_open`).
///
/// Yes and No first move the App's choice to themselves (Right toggles it,
/// as Left/Right/Tab do in the TUI), then send Enter, which acts on the
/// choice.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose prune confirmation is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_db_prune(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.db_prune_confirm_open {
        return false;
    }
    let title = db_prune_title(app.db_prune_confirm_days.unwrap_or_default());
    let yes = app.db_prune_confirm_is_yes();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_db_prune_dialog",
        &title,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, IRREVERSIBLE);
            yes_no_actions(ui, &palette, PRUNE_DELETE, yes);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {PRUNE_DELETE} deletes  Esc cancels"),
            );
        },
    );
    true
}

/// Title of the quit confirmation (armed by `/quit`, `/exit`, the File tab's
/// `Quit` and the GUI's close path).
pub const QUIT_CONFIRM_TITLE: &str = "Quit codemason?";

/// The quit confirmation's confirming button: it stops the app.
pub const QUIT_ACTION: &str = "Quit";

/// The quit confirmation's cancelling button. The request names it `Cancel`
/// rather than the other dialogs' `No`, because it answers "quit?" and not a
/// choice between two actions of the same kind.
pub const QUIT_CANCEL: &str = "Cancel";

/// The body the quit confirmation shows for `open` open sessions, `running` of
/// them running a turn.
///
/// Both counts are named, because they answer different questions: `open` is
/// what closing the window ends, `running` is what it cancels mid-flight.
///
/// # Arguments
///
/// * `open` - how many sessions are open (the focused one plus the parked ones).
/// * `running` - how many of those are running a turn right now.
///
/// # Returns
///
/// One sentence, singular or plural to match.
#[must_use]
pub fn quit_confirm_body(open: usize, running: usize) -> String {
    let sessions = if open == 1 { "session" } else { "sessions" };
    let headline = format!("{open} active {sessions} will be closed.");
    if running == 0 {
        return format!("{headline} No agent turn is running.");
    }
    if running == 1 {
        return format!("{headline} 1 agent turn is running and will be cancelled.");
    }
    format!("{headline} {running} agent turns are running and will be cancelled.")
}

/// Draw the quit confirmation (`App::quit_confirm_open`).
///
/// `/quit`, `/exit`, the File tab's `Quit`, Ctrl+D after Ctrl+C and the window
/// close all arm it through `App::request_quit`; nothing stops until `Quit` is
/// pressed. `Cancel` is selected when it opens, so a stray Enter quits nothing;
/// the buttons act through app-core's own arms (`ConfirmQuitApp`,
/// `CancelQuitApp`) rather than deciding anything here.
///
/// A click counts only when all of it was made with the dialog on the screen:
/// `Quit` can lie where the button of another question was (`answer_guard`).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose quit confirmation is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_quit(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.quit_confirm_open {
        return false;
    }
    let quit_selected = app.quit_confirm_is_quit();
    let (open, running) = app.quit_confirmation_counts();
    let body = quit_confirm_body(open, running);
    let palette = crate::palette::palette_for(app, ctx);
    let takes_clicks = answer_guard::draw(ctx, quit_slot(), app.quit_confirm_number()).takes_clicks;
    material_modal(
        ctx,
        &palette,
        "codemason_quit_confirm_dialog",
        QUIT_CONFIRM_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &body);
            let labels = (QUIT_ACTION, QUIT_CANCEL);
            two_option_actions(ui, &palette, labels, quit_selected, takes_clicks);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {QUIT_ACTION} quits  Esc cancels"),
            );
        },
    );
    true
}

/// The memory slot of the quit confirmation for [`answer_guard`].
fn quit_slot() -> egui::Id {
    egui::Id::unique("codemason_quit_confirm_shown")
}

/// Forget the quit confirmation, which is not drawn now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(super) fn reset_quit(ctx: &egui::Context) {
    answer_guard::forget(ctx, quit_slot());
}

/// Whether `key` would move to `Quit` in a quit confirmation that nobody has
/// seen yet. Without it, `Cancel` is selected, so that Enter cannot quit.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the dialogs are drawn.
/// * `app` - the App whose quit confirmation is read.
/// * `key` - the key that is about to be handled.
#[must_use]
pub(crate) fn is_unseen_quit_move(ctx: &egui::Context, app: &App, key: KeyInput) -> bool {
    app.quit_confirm_open
        && matches!(key.key, Key::Left | Key::Right | Key::Tab | Key::BackTab)
        && answer_guard::shown(ctx, quit_slot()) != Some(app.quit_confirm_number())
}

/// Title of the `/memory clear` confirmation (the TUI's title).
pub const MEMORY_CLEAR_TITLE: &str = "Clear this project's memory?";

/// Draw the `/compact prune --all` confirmation
/// (`App::compact_prune_confirm_open`).
///
/// Same two-option shape as [`show_db_prune`]: Yes and No first move the App's
/// choice to themselves (Right toggles it), then send Enter, which acts on the
/// choice.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose prune confirmation is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_compact_prune(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.compact_prune_confirm_open {
        return false;
    }
    let yes = app.compact_prune_confirm_is_yes();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_compact_prune_dialog",
        COMPACT_PRUNE_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, IRREVERSIBLE);
            yes_no_actions(ui, &palette, COMPACT_DELETE, yes);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {COMPACT_DELETE} deletes  Esc cancels"),
            );
        },
    );
    true
}

/// Title of the Memory panel's delete confirmation (the TUI's heading).
pub const MEMORY_DELETE_TITLE: &str = "Delete Memory?";

/// The title of the open row-action confirmation (`App::row_action_confirm`:
/// kill a sub-agent, cancel a background task, suspend, shut down or resume
/// a teammate, delete sessions), without the TUI's border padding.
///
/// # Arguments
///
/// * `app` - the App whose confirmation is read.
///
/// # Returns
///
/// The title, or `None` while no row action waits for an answer.
#[must_use]
pub fn row_action_title(app: &App) -> Option<String> {
    app.row_action_confirm
        .as_ref()
        .map(|pending| pending.action.title().trim().to_string())
}

/// Yes and No buttons over a two-option app-core dialog whose choice
/// Right toggles: the button first moves the choice to itself, then sends
/// Enter, which acts on the choice.
///
/// `confirm` is the confirming button's label: the action's own verb (`Delete`,
/// `Clear memory`, `Kill`) rather than a generic `Yes`, because the dialog's
/// most dangerous click is the one whose label should say what it does. The
/// cancelling button is [`CANCEL`]; [`two_option_actions`] takes the label for a
/// dialog that names it something else. The hint names whichever option the
/// App's cursor is on, so the reader always knows what Enter will do.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `confirm` - the confirming button's label.
/// * `yes_selected` - whether the App's cursor is on the confirming option.
fn yes_no_actions(ui: &mut egui::Ui, palette: &Palette, confirm: &str, yes_selected: bool) {
    let takes_clicks = !is_multiple_click(ui.ctx());
    two_option_actions(ui, palette, (confirm, CANCEL), yes_selected, takes_clicks);
}

/// [`yes_no_actions`] with the cancelling button's label chosen by the caller:
/// a dialog whose second answer reads better as `Cancel` (`Quit codemason?`)
/// than as `No` names it.
///
/// Both buttons move the App's two-option cursor to themselves (Right toggles
/// it) before sending Enter, and the one Enter will pick is drawn filled.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `labels` - the labels of the confirming and the cancelling button.
/// * `yes_selected` - whether the App's cursor is on the confirming option.
/// * `takes_clicks` - whether a click counts in this frame.
fn two_option_actions(
    ui: &mut egui::Ui,
    palette: &Palette,
    (confirm, cancel): (&str, &str),
    yes_selected: bool,
    takes_clicks: bool,
) {
    let enter = plain(Key::Enter);
    let right_then_enter = [plain(Key::Right), enter];
    let yes_keys: &[KeyInput] = if !takes_clicks {
        &[]
    } else if yes_selected {
        &[enter]
    } else {
        &right_then_enter
    };
    let no_keys: &[KeyInput] = if !takes_clicks {
        &[]
    } else if yes_selected {
        &right_then_enter
    } else {
        &[enter]
    };
    // The filled button is the one Enter picks: the emphasis follows the
    // App's cursor, so the dialog never shows one answer as the default
    // while Enter gives the other.
    let (yes_kind, no_kind) = if yes_selected {
        (ButtonKind::Filled, ButtonKind::Text)
    } else {
        (ButtonKind::Text, ButtonKind::Filled)
    };
    ui.add_space(space::SM);
    let responses = action_row(
        ui,
        palette,
        &[
            (confirm, yes_kind, yes_keys, true),
            (cancel, no_kind, no_keys, true),
        ],
    );
    // The fill tells a sighted reader which answer Enter picks; assistive
    // technology reads the same fact as the button's selected state.
    for (response, selected) in responses.iter().zip([yes_selected, !yes_selected]) {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_selected(selected));
    }
}

/// Draw the `/memory clear` confirmation (`App::memory_clear_confirm_open`).
/// No is selected when it opens, so a stray Enter clears nothing; memory is
/// cleared only by app-core's `ConfirmMemoryClear` on Yes.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose confirmation is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_memory_clear(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.memory_clear_confirm_open {
        return false;
    }
    let yes = app.memory_clear_confirm_is_yes();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_memory_clear_dialog",
        MEMORY_CLEAR_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, IRREVERSIBLE);
            yes_no_actions(ui, &palette, MEMORY_CLEAR_ACTION, yes);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {MEMORY_CLEAR_ACTION} clears  Esc cancels"),
            );
        },
    );
    true
}

/// Title of the `/queue clear` confirmation (the TUI's heading).
pub const QUEUE_CLEAR_TITLE: &str = "Clear the input queue?";

/// Draw the `Clear the input queue?` confirmation
/// (`App::queue_clear_confirm_open`), the Alt+Q menu's `Clear` row.
///
/// Same two-option shape as [`show_memory_clear`]: No is selected when it
/// opens, so a stray Enter clears nothing; Yes drains the queue in app-core's
/// `ConfirmQueueClear`.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose queue confirmation is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_queue_clear(ctx: &egui::Context, app: &mut App) -> bool {
    if !app.queue_clear_confirm_open {
        return false;
    }
    let yes = app.queue_clear_confirm_is_yes();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_queue_clear_dialog",
        QUEUE_CLEAR_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, IRREVERSIBLE);
            yes_no_actions(ui, &palette, QUEUE_CLEAR_ACTION, yes);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {QUEUE_CLEAR_ACTION} clears  Esc cancels"),
            );
        },
    );
    true
}

/// The **Merge it** confirmation's confirming button: it merges the request.
pub const MERGE_IT_CONFIRM_ACTION: &str = "Merge";

/// Draw the `Merge the request?` confirmation (`App::merge_it_confirm`) the Agent
/// ribbon's **Merge it** entry raises before it merges anything.
///
/// `Cancel` is selected when it opens, so a stray Enter merges nothing. `Merge`
/// runs app-core's `ConfirmMergeIt`, which reads the request the dialog named
/// from its forge and merges it only when it is green and mergeable; a request
/// that is not is refused by the alert box rather than merged.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose pending merge is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_merge_it_confirm(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(pending) = app.merge_it_confirm.as_ref() else {
        return false;
    };
    let body = codemason_app_core::app::merge_it::merge_it_confirm_body(&pending.request);
    let title = codemason_app_core::app::merge_it::MERGE_IT_CONFIRM_TITLE;
    let yes = app.merge_it_confirm_is_yes();
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_merge_it_dialog",
        title,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &body);
            ui.add_space(space::SM);
            material_hint(
                ui,
                &palette,
                "The request is checked first: one that is not green and mergeable is refused",
            );
            ui.add_space(space::LG);
            yes_no_actions(ui, &palette, MERGE_IT_CONFIRM_ACTION, yes);
            ui.add_space(space::LG);
            material_hint(
                ui,
                &palette,
                &format!("Left/Right move  Enter on {MERGE_IT_CONFIRM_ACTION} merges  Esc cancels"),
            );
        },
    );
    true
}

/// Draw the Memory panel's delete confirmation
/// (`App::pending_memory_delete`): the memory's id and preview; Enter
/// deletes it, Esc keeps it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose pending delete is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_memory_delete(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(pending) = app.pending_memory_delete.as_ref() else {
        return false;
    };
    let palette = crate::palette::palette_for(app, ctx);
    material_modal(
        ctx,
        &palette,
        "codemason_memory_delete_dialog",
        MEMORY_DELETE_TITLE,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &format!("Memory ID: {}", pending.id));
            material_hint(ui, &palette, &format!("Preview: {}", pending.preview));
            ui.add_space(space::LG);
            question_actions(ui, &palette, &[(CONFIRM, ENTER), (CANCEL, ESC)]);
            ui.add_space(space::LG);
            material_hint(ui, &palette, "Enter confirm  Esc cancel");
        },
    );
    true
}

/// The row-action dialog's worktree choice: the checkbox that also removes a
/// deleted session's checkout and the branch it has checked out.
pub const DELETE_WORKTREE: &str = "Delete its worktree and branch too";

/// The caption above the list of what a project delete removes.
pub const DELETED_CAPTION: &str = "Deleted for good:";

/// The accessible name of that list.
pub const DELETED_LABEL: &str = "What is deleted";

/// The keys of that list, told while it is longer than its room.
pub const SCROLL_HINT: &str = "PageUp/PageDown scroll the list";

/// Space beside the rows of the list, in points.
const LIST_INDENT: f32 = space::SM;

/// Draw what goes with a project and what stays: the files on Kubernetes, which
/// must not be missed, then the sessions and jobs in groups named with their
/// number, then what is kept. A group without entries is left out. All of it
/// scrolls in the room that is left, also by the keys that
/// [`prepare_row_action`] took, so that no line takes that room from the list.
///
/// # Returns
///
/// Whether it is longer than its room.
fn deletion_list(ui: &mut egui::Ui, palette: &Palette, contents: &ProjectContents) -> bool {
    let pages = ui.data_mut(|d| d.remove_temp::<f32>(pages_slot()));
    let sessions = [
        ("Active sessions", &contents.active),
        ("Archived sessions", &contents.archived),
        ("Sessions of config jobs", &contents.config_runs),
        ("Other sessions", &contents.other),
    ]
    .map(|(heading, sessions)| {
        let rows = sessions.iter().map(|session| {
            let detail = match session.below.len() {
                0 => String::new(),
                1 => "1 sub-session".to_string(),
                n => format!("{n} sub-sessions"),
            };
            (session.name.as_str(), detail)
        });
        (heading, rows.collect::<Vec<_>>())
    });
    let jobs = contents.jobs.iter().map(|job| {
        // First, so that a long schedule never cuts it off.
        let state = if job.is_paused { "paused, " } else { "" };
        (job.id.as_str(), format!("{state}{}", job.schedule))
    });
    let groups = sessions
        .into_iter()
        .chain([("Scheduled jobs", jobs.collect())]);
    let area = egui::ScrollArea::vertical()
        .id_salt("row_action_deleted")
        .auto_shrink([false, true])
        .min_scrolled_height(2.0 * DENSE_HEIGHT)
        .max_height(ui.available_height())
        .show(ui, |ui| {
            if let Some(pages) = pages {
                // Less than a page, so that a row stays in sight.
                let page = 0.8 * ui.clip_rect().height();
                ui.scroll_with_delta(egui::vec2(0.0, pages * page));
            }
            for line in contents
                .workspace_lines()
                .into_iter()
                .chain(contents.left_line())
            {
                text_line(ui, palette, &line);
            }
            let list = ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (heading, rows) in groups.filter(|(_, rows)| !rows.is_empty()) {
                    let heading = format!("{heading} ({})", rows.len());
                    let group = ui.scope(|ui| {
                        dense_group_heading(ui, palette, LIST_INDENT, &heading);
                        for (name, detail) in &rows {
                            dense_detail_item(ui, palette, 2.0 * LIST_INDENT, name, detail);
                        }
                    });
                    group.response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::List, true, &heading)
                    });
                }
            });
            list.response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::List, true, DELETED_LABEL));
            ui.add_space(space::SM);
            material_hint(ui, palette, &contents.kept_line());
        });
    area.content_size.y > area.inner_rect.height() + 0.5
}

/// Draw one line of the dialog's text that is to be noticed.
fn text_line(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let text = egui::RichText::new(text).size(crate::metrics::text_size::BODY);
    ui.label(text.color(crate::palette::rgb(palette.m3.on_surface)));
}

/// The memory slot of the pages that [`deletion_list`] has to scroll.
fn pages_slot() -> egui::Id {
    egui::Id::unique("codemason_row_action_pages")
}

/// Take Page Up and Page Down for the list of the row-action confirmation. The
/// App has no use for them there, and nothing in the list can have the focus.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
pub(super) fn prepare_row_action(ctx: &egui::Context) {
    let presses =
        |key| ctx.input_mut(|i| i.count_and_consume_key(egui::Modifiers::NONE, key)) as f32;
    let pages = presses(egui::Key::PageUp) - presses(egui::Key::PageDown);
    ctx.data_mut(|d| d.insert_temp(pages_slot(), pages));
}

/// The memory slot of the row-action confirmation for [`answer_guard`].
fn row_action_slot() -> egui::Id {
    egui::Id::unique("codemason_row_action_question")
}

/// Forget the row-action confirmation, which is not drawn now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(super) fn reset_row_action(ctx: &egui::Context) {
    answer_guard::forget(ctx, row_action_slot());
}

/// Which question the row-action confirmation had on the screen in the frame
/// before.
#[doc(hidden)]
#[must_use]
pub fn row_action_question_for_test(ctx: &egui::Context) -> Option<u64> {
    answer_guard::shown(ctx, row_action_slot())
}

/// Draw the destructive row-action confirmation (`App::row_action_confirm`)
/// the Agents, Teams and Sessions panels arm: its title names the action,
/// its body the target. No is selected when it opens; the action runs only
/// in app-core's `row_action_confirm_accept` on Yes.
///
/// A session delete whose session works in its own checkout also draws the
/// worktree choice ([`DELETE_WORKTREE`], toggled by `W` or a click): unticked, as
/// it opens, the session goes and its checkout and branch stay on disk; ticked,
/// the checkout and branch go too. The choice is a checkbox rather than a third
/// button, so the two-option cursor and what Enter means do not change.
///
/// A project delete can ask another question in the same place, so a click
/// counts only when all of it was made with that question on the screen
/// (`answer_guard`). It also lists all that goes with the project, and says what
/// stays; the list scrolls, and the question and its answers stay where they are.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose pending row action is read.
///
/// # Returns
///
/// `true` while the confirmation is open.
pub fn show_row_action(ctx: &egui::Context, app: &mut App) -> bool {
    let (Some(title), Some(action)) = (
        row_action_title(app),
        app.row_action_confirm
            .as_ref()
            .map(|pending| pending.action.clone()),
    ) else {
        return false;
    };
    let body = action.body();
    // The button names the verb, not `Yes`: this dialog's confirming click is
    // the destructive one.
    let confirm = action.confirm_label();
    let outcome = codemason_app_core::app::row_action_outcome_hint(&action);
    let yes = app.row_action_confirm_is_yes();
    // Read before the dialog is drawn: the checkbox flips this through `app`, and
    // the action is matched on in app-core when the answer is taken, never here.
    let worktree = app.row_action_worktree().cloned();
    let worktree_ticked = app.row_action_confirm_worktree();
    let question = match &action {
        RowAction::DeleteProject { round, .. } => *round,
        _ => 0,
    };
    let takes_clicks = answer_guard::draw(ctx, row_action_slot(), question).takes_clicks;
    let palette = crate::palette::palette_for(app, ctx);
    let answers = |ui: &mut egui::Ui, scrolls: bool| {
        ui.add_space(space::LG);
        two_option_actions(ui, &palette, (confirm, CANCEL), yes, takes_clicks);
        ui.add_space(space::LG);
        let toggle = codemason_app_core::app::ROW_ACTION_TOGGLE_HINT;
        if scrolls {
            material_hint(ui, &palette, &format!("{toggle}  {SCROLL_HINT}"));
        } else {
            material_hint(ui, &palette, toggle);
        }
    };
    if let Some(contents) = action.project_contents().filter(|it| !it.is_empty()) {
        material_modal_framed(
            ctx,
            &palette,
            "codemason_row_action_dialog",
            &title,
            WIDTH,
            Headline::Plain,
            &mut false,
            |ui, scrolls| {
                dialog_body(ui, &palette, &body);
                text_line(ui, &palette, DELETED_CAPTION);
                *scrolls = deletion_list(ui, &palette, contents);
            },
            |ui, scrolls| {
                answers(ui, *scrolls);
                material_hint(ui, &palette, &outcome);
            },
        );
        return true;
    }
    material_modal(
        ctx,
        &palette,
        "codemason_row_action_dialog",
        &title,
        WIDTH,
        |ui| {
            dialog_body(ui, &palette, &body);
            if let Some(worktree) = &worktree {
                ui.add_space(space::SM);
                let supporting = match &worktree.branch {
                    Some(branch) => format!("{} - branch {branch}", worktree.path.display()),
                    None => worktree.path.display().to_string(),
                };
                if crate::material::checkbox::checkbox_row(
                    ui,
                    &palette,
                    worktree_ticked,
                    DELETE_WORKTREE,
                    &supporting,
                )
                .clicked()
                    && !is_multiple_click(ui.ctx())
                {
                    app.row_action_confirm_toggle_worktree();
                }
            }
            answers(ui, false);
            if worktree.is_some() {
                material_hint(
                    ui,
                    &palette,
                    codemason_app_core::app::ROW_ACTION_WORKTREE_HINT,
                );
            }
            material_hint(ui, &palette, &outcome);
        },
    );
    true
}

/// Title of the full-memory view for memory `id` in `category` (the TUI's
/// title).
///
/// # Arguments
///
/// * `id` - the memory's id.
/// * `category` - its category.
///
/// # Returns
///
/// The dialog title.
#[must_use]
pub fn memory_view_title(id: i64, category: &str) -> String {
    format!("Memory #{id} - {category}")
}

/// Draw the full-memory view (`App::memory_view`) the Memory panel opens
/// with Enter: the memory's id, category, confidence, source and update
/// time, then its content. Esc (or the headline's close button) closes it
/// through app-core.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose memory view is read.
///
/// # Returns
///
/// `true` while the view is open.
pub fn show_memory_view(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(view) = app.memory_view.as_ref() else {
        return false;
    };
    let row = &view.row;
    let title = memory_view_title(row.id, &row.category);
    let palette = crate::palette::palette_for(app, ctx);
    let (_, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_memory_view_dialog",
        &title,
        WIDTH,
        super::output_view::CLOSE,
        |ui| {
            material_hint(ui, &palette, &format!("ID: {}", row.id));
            material_hint(ui, &palette, &format!("Category: {}", row.category));
            material_hint(ui, &palette, &format!("Confidence: {:.2}", row.confidence));
            material_hint(ui, &palette, &format!("Source: {}", row.source));
            material_hint(ui, &palette, &format!("Updated: {}", row.updated_at));
            ui.add_space(space::MD);
            ui.label("Content:");
            // Five metadata lines sit above the content.
            egui::ScrollArea::vertical()
                .id_salt("memory_view_content")
                .max_height(super::body_height(ctx, 0.6, MEMORY_VIEW_CHROME))
                .show(ui, |ui| {
                    ui.label(row.content.as_str());
                });
            ui.add_space(space::LG);
            material_hint(ui, &palette, "Esc close");
        },
    );
    // The headline's close button is Esc's click.
    if close {
        super::send_key(ctx, ESC);
    }
    true
}

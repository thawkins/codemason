//! The Cleanup pass's two modals: what is being removed while it runs, and
//! what it did once it has finished.
//!
//! The Cleanup dialog ([`crate::dialogs::cleanup`]) hands its ticked entries
//! here as a [`CleanupRun`] when Delete is chosen ([`start`]); the shell then
//! steps the pass one entry per frame (`App::cleanup_run_step`), so the window
//! keeps drawing and [`show_progress`] can say which item is going and how far
//! along the pass is. Stepping is what makes the modal honest: a pass driven
//! to the end in one call (`App::cleanup_selected_with`) freezes the frame it
//! runs in, and a dialog drawn before it would never be seen.
//!
//! When the last entry has been looked at the shell reports the result in the
//! transcript and hands it here ([`finish`]), and [`show_result`] lists what
//! was removed and what was kept, with the reason for each keep, until OK (or
//! Esc, or a click outside) dismisses it. So a completed cleanup is never
//! silent and never a guess: the pass says what it did.
//!
//! The progress modal cannot be dismissed: the removals are already underway,
//! and a cancel would have to promise something the pass cannot keep. Both
//! modals hold the keyboard ([`is_open`] is part of
//! [`crate::dialogs::overlay_open`]), so no key reaches the prompt while one is
//! up.
//!
//! Dependencies: `codemason-app-core` (the run and its report), `egui` (the
//! memory holding them) and this crate's Material dialog, button and feedback.

use codemason_app_core::app::cleanup::{CleanupReport, CleanupRun};
use egui::Id;

use crate::dialogs::{material_hint, material_modal, material_modal_response};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::material::feedback::linear_progress;
use crate::metrics::space;
use crate::palette::{Palette, rgb};

/// Title of the modal drawn while a pass removes its entries.
pub const PROGRESS_TITLE: &str = "Cleaning up";

/// Title of the modal that reports what a finished pass did.
pub const COMPLETE_TITLE: &str = "Cleanup complete";

/// The button that dismisses the completion modal.
pub const OK: &str = "OK";

/// What the progress modal says is happening to an entry.
///
/// # Arguments
///
/// * `label` - the entry the next step looks at.
///
/// # Returns
///
/// `Removing <label>`.
#[must_use]
pub fn progress_text(label: &str) -> String {
    format!("Removing {label}")
}

/// The count under the progress bar.
///
/// # Arguments
///
/// * `done` - how many entries the pass has looked at.
/// * `total` - how many it was given.
///
/// # Returns
///
/// `<done> of <total>`.
#[must_use]
pub fn progress_count(done: usize, total: usize) -> String {
    format!("{done} of {total}")
}

/// What the progress modal says under the entry being removed.
pub const PROGRESS_SUPPORTING: &str =
    "An item still in use is kept, and the reason is reported when the pass finishes.";

/// What the completion modal says when the pass kept everything it was given.
pub const ALL_KEPT: &str = "Nothing was removed: every ticked item was kept.";

/// Width of both modals, in points.
const WIDTH: f32 = 520.0;

/// The egui memory slot of the pass being stepped; present while it runs.
///
/// The value is an `Option` because egui's `remove_temp` reads a default out of
/// the entry it drops, and a cleanup pass has no meaningful default: an
/// `Option` keeps "a pass is running" and "the empty pass" apart.
fn run_id() -> Id {
    Id::unique("codemason_cleanup_run")
}

/// The egui memory slot of a finished pass's report; present until it is read.
fn result_id() -> Id {
    Id::unique("codemason_cleanup_result")
}

/// Hand a started pass to the modal. The shell steps it from then on
/// (`take_run`, `keep_run`, `finish`).
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `run` - the pass [`codemason_app_core::app::App::cleanup_run`] made.
pub fn start(ctx: &egui::Context, run: CleanupRun) {
    ctx.data_mut(|d| d.insert_temp(run_id(), Some(run)));
}

/// Take the pass out of the modal's state, so it can be stepped without
/// holding the memory open across the step.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The pass, or `None` when no pass is running.
#[must_use]
pub(crate) fn take_run(ctx: &egui::Context) -> Option<CleanupRun> {
    ctx.data_mut(|d| d.remove_temp::<Option<CleanupRun>>(run_id()))
        .flatten()
}

/// Put a pass that still has work left back, to be stepped on the next frame.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `run` - the pass, with at least one entry left.
pub(crate) fn keep_run(ctx: &egui::Context, run: CleanupRun) {
    ctx.data_mut(|d| d.insert_temp(run_id(), Some(run)));
}

/// Finish the pass: drop its run and hold its report until it is dismissed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `report` - what the pass did.
pub fn finish(ctx: &egui::Context, report: CleanupReport) {
    ctx.data_mut(|d| {
        d.remove_temp::<Option<CleanupRun>>(run_id());
        d.insert_temp(result_id(), report);
    });
}

/// Whether a pass is running and has not been stepped to its end yet.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub fn is_running(ctx: &egui::Context) -> bool {
    run(ctx).is_some()
}

/// The pass the modal is holding, if one is running.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
fn run(ctx: &egui::Context) -> Option<CleanupRun> {
    ctx.data(|d| d.get_temp::<Option<CleanupRun>>(run_id()))
        .flatten()
}

/// Whether a finished pass's report is waiting to be read.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub fn is_result_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<CleanupReport>(result_id()))
        .is_some()
}

/// Whether either modal is up, so the Cleanup pass holds the keyboard.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    is_running(ctx) || is_result_open(ctx)
}

/// Draw whichever of the two modals the Cleanup pass has up.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
pub fn show(ctx: &egui::Context, palette: &Palette) {
    if is_running(ctx) {
        show_progress(ctx, palette);
    } else {
        // A dismissed report is dropped by `show_result`, so the next frame has
        // nothing left to draw.
        show_result(ctx, palette);
    }
}

/// Draw the progress modal: how far along the pass is and which entry it is
/// removing. It takes no input, so Esc and a click on the backdrop leave it up.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
pub fn show_progress(ctx: &egui::Context, palette: &Palette) {
    let Some(run) = run(ctx) else {
        return;
    };
    let total = run.total();
    let done = run.done();
    let fraction = if total == 0 {
        0.0
    } else {
        done as f32 / total as f32
    };
    material_modal(
        ctx,
        palette,
        "codemason_cleanup_progress",
        PROGRESS_TITLE,
        WIDTH,
        |ui| {
            linear_progress(ui, palette, Some(fraction));
            ui.add_space(space::SM);
            ui.label(
                egui::RichText::new(progress_count(done, total))
                    .size(crate::metrics::text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant)),
            );
            if let Some(label) = run.next_label() {
                ui.add_space(space::XS);
                ui.label(
                    egui::RichText::new(progress_text(label))
                        .size(crate::metrics::text_size::BODY)
                        .color(rgb(palette.m3.on_surface)),
                );
            }
            ui.add_space(space::MD);
            material_hint(ui, palette, PROGRESS_SUPPORTING);
        },
    );
}

/// Draw the completion modal: what the pass removed, what it kept and why, and
/// one OK button.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` when it was dismissed this frame (OK, Esc or a click outside), so
/// the caller knows the report has been read.
pub fn show_result(ctx: &egui::Context, palette: &Palette) -> bool {
    let Some(report) = ctx.data(|d| d.get_temp::<CleanupReport>(result_id())) else {
        return false;
    };
    let mut ok = false;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_cleanup_result_modal",
        COMPLETE_TITLE,
        WIDTH,
        |ui| {
            ui.label(
                egui::RichText::new(report.summary())
                    .size(crate::metrics::text_size::BODY)
                    .color(rgb(palette.m3.on_surface)),
            );
            ui.add_space(space::SM);
            // Removed first: it is what the person asked for, and the reason a
            // row was kept only matters for what is left.
            for label in &report.removed {
                ui.label(
                    egui::RichText::new(removed_text(label))
                        .size(crate::metrics::text_size::BODY)
                        .color(rgb(palette.m3.on_surface)),
                );
            }
            if report.removed.is_empty() {
                ui.label(
                    egui::RichText::new(ALL_KEPT)
                        .size(crate::metrics::text_size::BODY)
                        .color(rgb(palette.m3.on_surface_variant)),
                );
            }
            if !report.skipped.is_empty() {
                ui.add_space(space::SM);
                for kept in &report.skipped {
                    ui.label(
                        egui::RichText::new(kept_text(kept))
                            .size(crate::metrics::text_size::SMALL)
                            .color(rgb(palette.m3.on_surface_variant)),
                    );
                }
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                ok = button(ui, palette, ButtonKind::Filled, None, OK).clicked();
            });
        },
    );
    let dismissed = ok || modal.should_close();
    if dismissed {
        ctx.data_mut(|d| {
            d.remove_temp::<CleanupReport>(result_id());
        });
    }
    dismissed
}

/// How the completion modal names a removed entry.
///
/// # Arguments
///
/// * `label` - the entry's label.
///
/// # Returns
///
/// `Removed <label>`.
#[must_use]
pub fn removed_text(label: &str) -> String {
    format!("Removed {label}")
}

/// How the completion modal names a kept entry, with the pass's reason.
///
/// # Arguments
///
/// * `kept` - the entry as the report holds it, `label: reason`.
///
/// # Returns
///
/// `Kept <label: reason>`.
#[must_use]
pub fn kept_text(kept: &str) -> String {
    format!("Kept {kept}")
}

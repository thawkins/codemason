//! The `Config > Test > Websearch test` dialog: what `/websearch test` reports,
//! one card per search engine `mf_search` can query.
//!
//! The dialog exists to answer "is web search working, and on which engines?" in
//! one read. Each card names an engine, says whether the reader's `websearch`
//! switch leaves it on ([`ENABLED`] / [`OFF`]), says whether the engine was
//! actually probed and how many results its probe returned, and carries the
//! error the engine answered with where there is one. An engine that never ran -
//! switched off, or keyed and missing its key - still gets a card saying which
//! of the two it is, because a shorter list would leave the reader guessing
//! whether an engine was absent or merely quiet.
//!
//! The rows are the same diagnostic the command runs
//! ([`codemason_app_core::app::probe_websearch_engines`]), which probes every
//! wired engine with a fixed query and returns per-engine counts and errors.
//!
//! The dialog is **read only**: it opens no field and writes nothing. Its only
//! control is the headline's close and a **Close** button, because the reading
//! it offers is a snapshot of a live probe rather than a setting. Changing an
//! engine's switch or its key is the `Config > Setup > Websearch` dialog's job.
//!
//! The probe is a network test, so it runs off the UI thread: [`open`] hands it
//! to the window's runtime and the dialog draws a spinner (with the engines it
//! will report) until the answer lands. A window with no runtime - a harness, a
//! headless host - says so in place of the cards rather than hanging on a probe
//! that was never spawned, and a probe that fails unexpectedly says that.
//!
//! Whether it is open and the rows it holds are GUI state (egui memory), not App
//! state: no other frontend draws this dialog. While it is up the shell sends no
//! keys to the App, so it is one of the overlays
//! [`crate::dialogs::overlay_open`] reports.
//!
//! Dependencies: `codemason-app-core` (the probe and its row type), `egui`,
//! `tokio` (the runtime the probe is spawned on), and this crate's Material
//! components and palette.

use std::sync::{Arc, Mutex};

use codemason_app_core::app::{WebsearchEngineProbe, probe_websearch_engines};
use egui::{Id, RichText};
use tokio::runtime::Handle;

use crate::dialogs::{body_height, material_hint, material_modal_closable};
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::material::feedback::circular_progress;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, readable_text, rgb};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Web search test";

/// The button that closes the dialog.
pub const CLOSE: &str = "Close";

/// The accessible name (and hover text) of the headline's close ("X") button.
///
/// It is named apart from [`CLOSE`] rather than "Close", so the two buttons a
/// screen reader reaches are told apart: one dismisses the reading, the other
/// leaves by the action row.
pub const DISMISS: &str = "Close dialog";

/// The badge on a card whose engine the config switch leaves on.
pub const ENABLED: &str = "Enabled";

/// The badge on a card whose engine the config switch turned off.
pub const OFF: &str = "Off";

/// The line under a card whose engine is on but has no key, so it was never
/// queried.
pub const NO_KEY: &str = "Results: not probed - no API key is stored for this engine.";

/// The line under a card whose engine is switched off, so it was never queried.
pub const SWITCHED_OFF: &str = "Results: not probed - the engine is switched off.";

/// Shown while the probe is running.
pub const RUNNING: &str = "Probing every engine...";

/// Shown in place of the cards when the window has no runtime to probe on.
pub const NO_RUNTIME: &str = "This window has no async runtime, so nothing was probed. Run `/websearch test` in the \
     message window instead.";

/// The hint above the cards; the dialog writes nothing, so it says where a
/// setting is changed.
const HINT: &str = "A live probe of every search engine, as `/websearch test` runs it. \
                    Read only: change an engine's switch or key in Config > Setup > Websearch.";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// The share of the window's height the engine cards may take, so the totals
/// and the Close button are always on screen.
const CARDS_SHARE: f32 = 0.6;

/// The points the rest of the dialog needs: its headline, the hint above the
/// cards, the totals line and the action row.
const CHROME: f32 = 210.0;

/// What the dialog is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// The probe is running; the rows are not known yet.
    Running,
    /// The probe answered with one row per engine.
    Ready(Vec<WebsearchEngineProbe>),
    /// The probe could not run or could not finish, with the reason.
    Failed(String),
}

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// What is on screen.
    phase: Phase,
    /// Where the spawned probe lands its rows, and how [`State::collect`] finds
    /// them without the probe having to know about this state at all.
    ///
    /// A probe left running by a dialog the reader closed writes into the slot
    /// it was handed, which the reopened dialog no longer reads, so a late
    /// answer can never overwrite a newer one.
    landed: Arc<Mutex<Option<Phase>>>,
}

impl State {
    /// Take a probe's answer once it has landed, so the cards replace the
    /// spinner.
    fn collect(&mut self) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        // A panic while the lock was held cannot have left the slot's `Option`
        // in a broken state, so its contents are read either way.
        let landed = match self.landed.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(phase) = landed {
            self.phase = phase;
        }
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_websearch_test_dialog")
}

/// Open the dialog and start the probe on `runtime`.
///
/// The probe runs the same diagnostic `/websearch test` runs, on the window's
/// own runtime so the UI thread never waits for the network. A caller with no
/// runtime (`open_failed`'s message) still gets the dialog: it reports why it
/// has nothing to show instead of appearing to hang.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `runtime` - the runtime the probe is spawned on, or `None` when this window
///   has none.
pub fn open(ctx: &egui::Context, runtime: Option<&Handle>) {
    let Some(runtime) = runtime else {
        open_failed(ctx, NO_RUNTIME.to_string());
        return;
    };
    let landed = Arc::new(Mutex::new(None));
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                phase: Phase::Running,
                landed: Arc::clone(&landed),
            },
        );
    });
    let wake = ctx.clone();
    runtime.spawn(async move {
        let outcome = match probe_websearch_engines().await {
            Ok(rows) => Phase::Ready(rows),
            Err(reason) => Phase::Failed(reason),
        };
        // INTENTIONAL: a locked-out slot means the window is going away; the
        // rows have nowhere to go and nothing else depends on them.
        if let Ok(mut slot) = landed.lock() {
            *slot = Some(outcome);
        }
        // The dialog is drawn again on this frame, with the cards in place of
        // the spinner.
        wake.request_repaint_of(egui::ViewportId::ROOT);
    });
}

/// Open the dialog on rows that are already known.
///
/// This is the entry point for a caller that has the probe's answer without
/// running it: a test seeding the cards it asserts on, and
/// `open_failed`'s mirror for a report that came from somewhere else.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `rows` - one row per engine, as
///   [`codemason_app_core::app::websearch_probe::rows`] builds them.
pub fn open_with_results(ctx: &egui::Context, rows: Vec<WebsearchEngineProbe>) {
    insert(ctx, Phase::Ready(rows));
}

/// Open the dialog saying why it has nothing to report.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `reason` - what went wrong, shown in place of the cards.
fn open_failed(ctx: &egui::Context, reason: String) {
    insert(ctx, Phase::Failed(reason));
}

/// Open the dialog on `phase`, with no probe behind it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `phase` - what the dialog starts out showing.
fn insert(ctx: &egui::Context, phase: Phase) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                phase,
                landed: Arc::new(Mutex::new(None)),
            },
        );
    });
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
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
/// `true` while the dialog is open (it reports `false` on the frame that closes
/// it).
pub fn show(ctx: &egui::Context, palette: &Palette) -> bool {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return false;
    };
    state.collect();
    let mut close = false;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_websearch_test_modal",
        TITLE,
        WIDTH,
        DISMISS,
        |ui| {
            material_hint(ui, palette, HINT);
            ui.add_space(space::MD);
            match &state.phase {
                Phase::Running => running(ui, palette),
                Phase::Failed(reason) => {
                    dialog_error(ui, palette, reason);
                }
                Phase::Ready(rows) => {
                    // The cards scroll in their own list, so the totals under
                    // them and the Close button stay where they are however
                    // many engines the build knows.
                    let height = body_height(ui.ctx(), CARDS_SHARE, CHROME);
                    egui::ScrollArea::vertical()
                        .id_salt("codemason_websearch_test_cards")
                        .max_height(height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for row in rows {
                                engine_card(ui, palette, row);
                                ui.add_space(space::MD);
                            }
                        });
                    ui.add_space(space::SM);
                    totals(ui, palette, rows);
                }
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                close = button(ui, palette, ButtonKind::Text, None, CLOSE).clicked();
            });
        },
    );
    if close || headline_closed || modal.should_close() {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    true
}

/// Draw the wait: the spinner and what it is waiting for.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
fn running(ui: &mut egui::Ui, palette: &Palette) {
    ui.horizontal(|ui| {
        circular_progress(ui, palette, RUNNING);
        ui.label(
            RichText::new(RUNNING)
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    });
}

/// Draw one engine's card: its name, its switch state, its result count and the
/// error it answered with.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `row` - the engine's diagnostic row, drawn as it is (nothing here edits it).
fn engine_card(ui: &mut egui::Ui, palette: &Palette, row: &WebsearchEngineProbe) {
    let m3 = &palette.m3;
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(row.name)
                    .size(text_size::TITLE)
                    .color(rgb(m3.on_surface)),
            );
            // The badge is the switch's own state, not the engine's health: a
            // keyed engine that is on but has no key reads "Enabled" and says
            // why it was not probed on its result line.
            badge(
                ui,
                palette,
                if row.switched_on {
                    BadgeTone::Success
                } else {
                    BadgeTone::Neutral
                },
                if row.switched_on { ENABLED } else { OFF },
            );
        });
        ui.label(
            RichText::new(row.blurb)
                .size(text_size::SMALL)
                .color(rgb(m3.on_surface_variant)),
        );
        ui.add_space(space::SM);
        ui.label(
            RichText::new(results_line(row))
                .size(text_size::SMALL)
                .color(result_colour(palette, row)),
        );
        if !row.error.is_empty() {
            ui.add_space(space::XS);
            // The probe's own words, wrapped: an engine's error names the
            // status or the parse failure, and cutting it would hide the cause.
            ui.label(
                RichText::new(&row.error)
                    .size(text_size::SMALL)
                    .color(readable_text(rgb(m3.surface_container_high), palette.error)),
            );
        }
    });
}

/// What an engine's result line says.
///
/// # Arguments
///
/// * `row` - the engine's diagnostic row.
///
/// # Returns
///
/// The count when the engine was probed, else which of the two reasons it was
/// not.
#[must_use]
fn results_line(row: &WebsearchEngineProbe) -> String {
    if !row.switched_on {
        return SWITCHED_OFF.to_string();
    }
    if !row.available {
        return NO_KEY.to_string();
    }
    let noun = if row.result_count == 1 {
        "result"
    } else {
        "results"
    };
    format!("Results: {} {noun}", row.result_count)
}

/// The colour an engine's result line is drawn in.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `row` - the engine's diagnostic row.
///
/// # Returns
///
/// The error role when the engine answered with an error, lifted to a readable
/// contrast on the dialog's surface; the ordinary supporting role otherwise.
#[must_use]
fn result_colour(palette: &Palette, row: &WebsearchEngineProbe) -> egui::Color32 {
    if row.error.is_empty() {
        rgb(palette.m3.on_surface_variant)
    } else {
        readable_text(rgb(palette.m3.surface_container_high), palette.error)
    }
}

/// Draw the closing line: how many engines answered, and how many results that
/// was in total, as `/websearch test` totals its table.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `rows` - every engine's diagnostic row.
fn totals(ui: &mut egui::Ui, palette: &Palette, rows: &[WebsearchEngineProbe]) {
    let probed = rows.iter().filter(|row| row.available).count();
    let answered = rows
        .iter()
        .filter(|row| row.available && row.result_count > 0)
        .count();
    let failed = rows
        .iter()
        .filter(|row| row.available && !row.error.is_empty())
        .count();
    let raw: usize = rows.iter().map(|row| row.result_count).sum();
    let mut line = format!(
        "{probed} of {} engines probed, {answered} answered, {raw} raw result(s)",
        rows.len()
    );
    if failed > 0 {
        line.push_str(&format!(", {failed} with an error"));
    }
    ui.label(
        RichText::new(line)
            .size(text_size::SMALL)
            .color(rgb(palette.m3.on_surface_variant)),
    );
}

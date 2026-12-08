//! The research run card: a research run's progress drawn as a Material card
//! in the transcript of the session that started it.
//!
//! app-core tracks each run in `App::research_progress` and rewrites one
//! message per run in the transcript (`ResearchProgress::render`), whose first
//! line the transcript recognises as [`TranscriptBlock::ResearchRun`]. This
//! module draws that message instead of its ASCII log: the block names the run,
//! [`run_ui`] is handed the live tracker, and the message text stays the
//! fallback for a tracker that has since been replaced.
//!
//! # Why a card and not the log
//!
//! A run reports a step per event, and a full-tier run has seventeen pipeline
//! steps, each reported more than once. Every one of those steps also collapses
//! onto one `SessionPhase` in the tracker, so a monospace list of them reads as
//! dozens of near-identical lines whose phase column repeats and whose detail
//! is a full sentence. This card reduces that to one picture and one line:
//!
//! | band | what it says | replaced |
//! | --- | --- | --- |
//! | header | the run's name, and a marker that turns while it runs | `Research progress - <name>` |
//! | topic | what the run is about, one line | `Topic: ...` |
//! | rail ([`crate::material::stepper`]) | which phase the run is in, of the phases it has reported | one row per step |
//! | activity | the last step's detail, one line, cut at the edge | the detail of every row |
//! | counters | `12 fetched - 1 failed - 3 excluded`, zeros omitted | `Web fetch totals: ...` |
//! | bar | how much of the web phase's window has gone | `Web phase: 41s left`, re-drawn every second |
//! | disclosure | `28 steps`, opening the log these replaced | the log itself |
//!
//! Three rules do the work, and they are the reason a step is not simply
//! redrawn smaller:
//!
//! - **Colour carries state, text does not.** Only the rail's nodes, the bar
//!   and the state badge are coloured; the topic, activity, counters and log
//!   are `on_surface` or `on_surface_variant`. The old view coloured a whole
//!   sentence `palette.error`, which is both loud and, on several themes,
//!   below the contrast floor for small text.
//! - **One line per phase, not per event.** [`phase_rows`] groups the tracker's
//!   steps by phase and keeps the last status, so ten synthesis steps are one
//!   node.
//! - **Nothing is deleted.** Every step is one click away in the disclosure,
//!   demoted to the small size and cut at the edge, so the card never hides a
//!   fact - it only stops repeating it.
//!
//! A `/research deck` run draws the same card over its fixed stage list
//! ([`DeckTracker`]), so one run is one shape whichever command started it.
//!
//! Dependencies: `codemason-app-core` (the trackers) and this crate's Material
//! components, palette, metrics and icons.

use std::time::Instant;

use codemason_app_core::deck_progress::{DeckStepStatus, DeckTracker};
use codemason_app_core::research_progress::{ResearchProgress, ResearchStep, StepStatus};
use egui::{RichText, Role, Sense, WidgetInfo};

use crate::icons::{Icon, icon_label};
use crate::material::badge::{BadgeTone, badge};
use crate::material::card::{CardKind, card_frame};
use crate::material::feedback::{circular_progress_sized, linear_progress};
use crate::material::label_large;
use crate::material::list::{Disclosure, dense_item};
use crate::material::stepper::{Step, StepState, stepper};
use crate::material::strip::{Weight, line};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible name of a run's card, before the run's own name.
pub const RUN_LABEL: &str = "Research progress";

/// Accessible name of a research run's phase rail.
pub const PHASES_LABEL: &str = "Research phases";

/// Accessible name of a deck run's stage rail.
pub const STAGES_LABEL: &str = "Deck stages";

/// Accessible name of a running card's marker.
pub const RUNNING_LABEL: &str = "Research run under way";

/// The word a finished run's badge carries.
pub const COMPLETE_WORD: &str = "Complete";

/// The word a failed run's badge carries.
pub const FAILED_WORD: &str = "Failed";

/// What the activity line says before the run has reported a step.
pub const STARTING: &str = "Starting";

/// Size of the header's marker, in points.
const MARKER: f32 = 16.0;

/// Tallest the opened log may grow before it scrolls, in points.
const LOG_MAX_HEIGHT: f32 = 160.0;

/// The phases a run reports, in the order they happen
/// ([`codemason_research::session::SessionPhase::as_str`]).
///
/// A rail is built from the phases a run has actually named, in this order, so
/// a tiered run shows its own seven and a supervisor run its own four without
/// the card knowing which mode it is drawing.
pub const PHASE_ORDER: &[&str] = &[
    "setup",
    "web",
    "local",
    "specs",
    "synthesize",
    "assemble",
    "finalize",
    "supervisor_plan",
    "supervisor_delegate",
    "supervisor_synthesize",
    "supervisor_finalize",
];

/// How a run ended, or that it has not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The run is still going.
    Running,
    /// The run finished and wrote its report.
    Complete,
    /// The run stopped on an error.
    Failed,
}

/// One phase of a research run, as the rail and the activity line see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseRow {
    /// The phase's name, as `SessionPhase::as_str` spells it.
    pub phase: &'static str,
    /// The last status the run reported for it.
    pub status: StepStatus,
}

/// How `progress` ended.
///
/// A run that stopped is only a failure when its last step reported an error:
/// `/research cluster` finishes without a source count, so the count cannot
/// decide it.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// [`Outcome::Running`] while it is going, else [`Outcome::Failed`] when its
/// last step is an error and [`Outcome::Complete`] otherwise.
#[must_use]
pub fn outcome(progress: &ResearchProgress) -> Outcome {
    if progress.is_running() {
        return Outcome::Running;
    }
    if let Some(deck) = &progress.deck {
        return if deck.failure.is_some() {
            Outcome::Failed
        } else {
            Outcome::Complete
        };
    }
    match progress.steps.last().map(|step| step.status) {
        Some(StepStatus::Error) => Outcome::Failed,
        _ => Outcome::Complete,
    }
}

/// The phase rail of a research run: the phases its steps named, in
/// [`PHASE_ORDER`], each with the last status reported for it.
///
/// Grouping is what turns seventeen pipeline steps into the phases they belong
/// to. A phase the run never named is left out rather than drawn pending, so
/// the rail is as long as the run, not as long as the pipeline could be.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// One row per reported phase, in run order.
#[must_use]
pub fn phase_rows(progress: &ResearchProgress) -> Vec<PhaseRow> {
    let mut rows: Vec<PhaseRow> = Vec::new();
    for step in &progress.steps {
        match rows.iter_mut().find(|row| row.phase == step.phase) {
            Some(row) => row.status = step.status,
            None => rows.push(PhaseRow {
                phase: step.phase,
                status: step.status,
            }),
        }
    }
    rows.sort_by_key(|row| {
        PHASE_ORDER
            .iter()
            .position(|phase| *phase == row.phase)
            .unwrap_or(PHASE_ORDER.len())
    });
    rows
}

/// The rail state a step status maps to.
///
/// A step that is still `Started` when the run has stopped is drawn pending
/// rather than current: nothing is running any more, and a node that keeps
/// turning on a finished card would say otherwise.
fn step_state(status: StepStatus, running: bool) -> StepState {
    match status {
        StepStatus::Started if running => StepState::Current,
        StepStatus::Started => StepState::Pending,
        StepStatus::Done => StepState::Done,
        StepStatus::Error => StepState::Failed,
        StepStatus::Excluded | StepStatus::Skipped => StepState::Skipped,
    }
}

/// The rail state a deck stage status maps to, with [`step_state`]'s rule for a
/// stage a stopped run never finished.
fn stage_state(status: DeckStepStatus, running: bool) -> StepState {
    match status {
        DeckStepStatus::Started if running => StepState::Current,
        DeckStepStatus::Started => StepState::Pending,
        DeckStepStatus::Done => StepState::Done,
        DeckStepStatus::Skipped => StepState::Skipped,
    }
}

/// Share of the web phase's window that has gone.
///
/// # Arguments
///
/// * `deadline` - when the phase ends.
/// * `total_secs` - the window the phase was given, in seconds.
/// * `now` - the instant to measure from.
///
/// # Returns
///
/// The elapsed share, 0.0 to 1.0; 1.0 for a window of no seconds.
#[must_use]
pub fn deadline_fraction(deadline: Instant, total_secs: u64, now: Instant) -> f32 {
    if total_secs == 0 {
        return 1.0;
    }
    let left = deadline.saturating_duration_since(now).as_secs_f32();
    (1.0 - left / total_secs as f32).clamp(0.0, 1.0)
}

/// The one line a run is doing now: the last step's detail, first line only.
///
/// The phase is not repeated here - the rail's current node already names it.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// The detail's first line, or [`STARTING`] before the run reports one.
#[must_use]
pub fn activity(progress: &ResearchProgress) -> String {
    let detail = match &progress.deck {
        Some(deck) => deck.rows.last().map(|row| row.detail.clone()),
        None => progress.steps.last().map(|step| step.detail.clone()),
    };
    match detail {
        Some(detail) => match detail.lines().next() {
            Some(first) if !first.trim().is_empty() => first.trim().to_string(),
            _ => STARTING.to_string(),
        },
        None => STARTING.to_string(),
    }
}

/// The run's counts, as the card states them: zeros left out, so a clean run
/// says one thing.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// `12 fetched`, `1 failed`, `3 excluded` while it runs; `40 sources`,
/// `6 PDFs`, `2 YouTube videos` once it has finished.
#[must_use]
pub fn counters(progress: &ResearchProgress) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(total) = progress.total_sources {
        out.push(format!("{total} source{}", plural(total)));
        if progress.pdf_count > 0 {
            out.push(format!(
                "{} PDF{}",
                progress.pdf_count,
                plural(progress.pdf_count)
            ));
        }
        if progress.youtube_count > 0 {
            out.push(format!(
                "{} YouTube video{}",
                progress.youtube_count,
                plural(progress.youtube_count)
            ));
        }
    } else {
        if progress.fetched_count > 0 {
            out.push(format!("{} fetched", progress.fetched_count));
        }
        if progress.failed_count > 0 {
            out.push(format!("{} failed", progress.failed_count));
        }
        if progress.excluded_live > 0 {
            out.push(format!("{} excluded", progress.excluded_live));
        }
    }
    out
}

/// The suffix that makes a count read as English.
fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// One step of the opened log: the phase and the detail's first line.
///
/// The phase stays in the log because a log without it cannot be read once it
/// is open; it is the *summary* that drops it.
fn log_text(step: &ResearchStep) -> String {
    let detail = step.detail.lines().next().unwrap_or_default().trim();
    if detail.is_empty() {
        step.phase.to_string()
    } else {
        format!("{} - {detail}", step.phase)
    }
}

/// One stage of a deck run's opened log.
fn stage_log_text(row: &codemason_app_core::deck_progress::DeckStageRow) -> String {
    format!("{} - {}{}", row.stage.label(), row.counter(), row.detail)
}

/// The disclosure's own word for what it opens.
fn disclosure_word(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", plural(count))
}

/// Draw `progress` as a card in `ui`.
///
/// # Arguments
///
/// * `ui` - the transcript, where the message this card replaces sits.
/// * `palette` - the colours to draw with.
/// * `progress` - the run's live tracker.
pub fn run_ui(ui: &mut egui::Ui, palette: &Palette, progress: &ResearchProgress) {
    let outcome = outcome(progress);
    let frame = card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = space::SM;
        header(ui, palette, progress, outcome);
        line(
            ui,
            palette,
            &progress.topic,
            text_size::SMALL,
            rgb(palette.m3.on_surface_variant),
            Weight::Regular,
        );
        ui.add_space(space::XS);
        match &progress.deck {
            Some(deck) => deck_body(ui, palette, progress, deck, outcome),
            None => research_body(ui, palette, progress, outcome),
        }
    });
    let response = ui.interact(
        frame.response.rect,
        ui.scope_id().with(("research_run", &progress.name)),
        Sense::hover(),
    );
    let name = format!("{RUN_LABEL} - {}", progress.name);
    response.widget_info(|| WidgetInfo::labeled(Role::Group, true, &name));
}

/// The card's first row: a marker, the run's name and, once it has stopped, the
/// word that says how it ended.
///
/// A running card carries no badge: the marker turns, and a word beside it
/// would say the same thing twice.
fn header(ui: &mut egui::Ui, palette: &Palette, progress: &ResearchProgress, outcome: Outcome) {
    ui.horizontal(|ui| {
        marker(ui, palette, outcome);
        ui.add_space(space::SM);
        ui.label(
            RichText::new(&progress.name)
                .font(label_large(ui.ctx()))
                .color(rgb(palette.m3.on_surface)),
        );
        if let Some((tone, word)) = state_badge(outcome) {
            ui.add_space(space::SM);
            badge(ui, palette, tone, word);
        }
    });
}

/// The turning marker while a run is going, and the mark it ended on.
fn marker(ui: &mut egui::Ui, palette: &Palette, outcome: Outcome) {
    match outcome {
        Outcome::Running => {
            circular_progress_sized(ui, palette, MARKER, RUNNING_LABEL);
        }
        Outcome::Complete => {
            ui.label(icon_label(ui.ctx(), Icon::Check, MARKER, palette.success));
        }
        Outcome::Failed => {
            ui.label(icon_label(ui.ctx(), Icon::Cross, MARKER, palette.error));
        }
    }
}

/// The badge a stopped run carries, if any.
fn state_badge(outcome: Outcome) -> Option<(BadgeTone, &'static str)> {
    match outcome {
        Outcome::Running => None,
        Outcome::Complete => Some((BadgeTone::Success, COMPLETE_WORD)),
        Outcome::Failed => Some((BadgeTone::Error, FAILED_WORD)),
    }
}

/// A research run's rail, activity, counters, deadline bar and log.
fn research_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    outcome: Outcome,
) {
    let running = outcome == Outcome::Running;
    let rows = phase_rows(progress);
    let steps: Vec<Step<'_>> = rows
        .iter()
        .map(|row| Step::new(phase_title(row.phase), step_state(row.status, running)))
        .collect();
    if !steps.is_empty() {
        stepper(ui, palette, &steps, PHASES_LABEL);
    }
    ui.add_space(space::XS);
    activity_and_counts(ui, palette, progress);
    deadline(ui, palette, progress);
    log(
        ui,
        palette,
        &progress.name,
        progress.steps.len(),
        "step",
        |ui| {
            for step in &progress.steps {
                line(
                    ui,
                    palette,
                    &log_text(step),
                    text_size::SMALL,
                    rgb(palette.m3.on_surface_variant),
                    Weight::Regular,
                );
            }
        },
    );
}

/// A deck run's rail, activity and log.
fn deck_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    deck: &DeckTracker,
    outcome: Outcome,
) {
    let running = outcome == Outcome::Running;
    let steps: Vec<Step<'_>> = deck
        .rows
        .iter()
        .map(|row| Step::new(row.stage.label(), stage_state(row.status, running)))
        .collect();
    if !steps.is_empty() {
        stepper(ui, palette, &steps, STAGES_LABEL);
    }
    ui.add_space(space::XS);
    activity_and_counts(ui, palette, progress);
    if let Some(reason) = &deck.failure {
        line(
            ui,
            palette,
            &format!("{FAILED_WORD}: {reason}"),
            text_size::SMALL,
            palette.error,
            Weight::Regular,
        );
    }
    log(
        ui,
        palette,
        &progress.name,
        deck.rows.len(),
        "stage",
        |ui| {
            for row in &deck.rows {
                line(
                    ui,
                    palette,
                    &stage_log_text(row),
                    text_size::SMALL,
                    rgb(palette.m3.on_surface_variant),
                    Weight::Regular,
                );
            }
        },
    );
}

/// The activity line and, beside it, the counts that are not zero.
fn activity_and_counts(ui: &mut egui::Ui, palette: &Palette, progress: &ResearchProgress) {
    line(
        ui,
        palette,
        &activity(progress),
        text_size::BODY,
        rgb(palette.m3.on_surface),
        Weight::Regular,
    );
    let counts = counters(progress);
    if counts.is_empty() {
        return;
    }
    let ink = rgb(palette.m3.on_surface_variant);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        for (index, count) in counts.iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("-").size(text_size::SMALL).color(ink));
            }
            ui.label(RichText::new(count).size(text_size::SMALL).color(ink));
        }
    });
}

/// The web phase's window as a bar, once one is running.
///
/// The bar is the only clock on the card: the seconds left are stated once,
/// beside it, instead of a text line rebuilding every second in two places.
fn deadline(ui: &mut egui::Ui, palette: &Palette, progress: &ResearchProgress) {
    let (Some(deadline), Some(total)) = (progress.web_phase_deadline, progress.web_phase_secs)
    else {
        return;
    };
    let now = Instant::now();
    let left = deadline.saturating_duration_since(now);
    if left.is_zero() {
        return;
    }
    let ink = rgb(palette.m3.on_surface_variant);
    let fraction = deadline_fraction(deadline, total, now);
    ui.horizontal(|ui| {
        let room = (ui.available_width() - space::XL).max(1.0);
        ui.allocate_ui_with_layout(
            egui::vec2(room, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                linear_progress(ui, palette, Some(fraction));
            },
        );
        ui.label(
            RichText::new(format!("{}s", left.as_secs()))
                .size(text_size::SMALL)
                .color(ink),
        );
    });
    // Tick the countdown once a second.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

/// The disclosure that opens the log the card stands in for.
///
/// Nothing the tracker reported is dropped, so the card can be quiet without
/// hiding a fact. The open state is kept in egui's memory, keyed by the run, so
/// it survives a frame.
fn log(
    ui: &mut egui::Ui,
    palette: &Palette,
    name: &str,
    count: usize,
    noun: &str,
    rows: impl FnOnce(&mut egui::Ui),
) {
    if count == 0 {
        return;
    }
    // Stable per card: the transcript's message id is the ui's, and the run's
    // name salts it, so two runs' disclosures open independently.
    let id = ui.make_persistent_id(("research_run_log", name));
    let open = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    let disclosure = if open {
        Disclosure::Expanded
    } else {
        Disclosure::Collapsed
    };
    let word = disclosure_word(count, noun);
    let response = dense_item(ui, palette, 0.0, disclosure, None, &word, &[]);
    if response.clicked() {
        ui.data_mut(|data| data.insert_temp(id, !open));
    }
    if !open {
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .max_height(LOG_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, rows);
}

/// The word a phase is shown with on the rail.
///
/// The tracker's phases are snake_case identifiers (`supervisor_delegate`); a
/// rail is read, so each is titled.
#[must_use]
pub fn phase_title(phase: &'static str) -> &'static str {
    match phase {
        "setup" => "Setup",
        "web" => "Web",
        "local" => "Local",
        "specs" => "Specs",
        "synthesize" => "Synthesis",
        "assemble" => "Assemble",
        "finalize" => "Finalize",
        "supervisor_plan" => "Plan",
        "supervisor_delegate" => "Research",
        "supervisor_synthesize" => "Synthesis",
        "supervisor_finalize" => "Finalize",
        other => other,
    }
}

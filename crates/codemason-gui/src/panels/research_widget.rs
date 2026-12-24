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
//! | header | `Codemason Research Tool: <run>`, and a marker that turns while it runs | `Research progress - <name>` |
//! | topic | what the run is about, one line | `Topic: ...` |
//! | rail ([`crate::material::stepper`]) | which phase the run is in, of the phases it has reported | one row per step |
//! | activity | the last step's detail, one line, cut at the edge | the detail of every row |
//! | counters | `12 fetched - 1 failed - 3 excluded`, zeros omitted | `Web fetch totals: ...` |
//! | bar | how much of the web phase's window has gone | `Web phase: 41s left`, re-drawn every second |
//! | disclosure | `28 steps`, opening the log these replaced | the log itself |
//!
//! The rail, the activity line and the counters are drawn while the run goes
//! as well as after it (R-30): a run takes minutes, and a card that only turns
//! a marker says nothing about how far it has got. A running card adds one
//! line under its header, [`progress_line`]: the phase it is in of the phases
//! its mode runs, the web queries searched of those decomposed, and the time
//! since it started (`phase 2/7 - 12/20 queries - 3m12s`).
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
//! - **Nothing is deleted.** The disclosure opens the run's whole record - the
//!   progress message's own body, status icons, continuation lines, resolved
//!   options and final totals included - so the card never hides a fact: it
//!   only stops repeating it above the fold.
//!
//! A run that reports its stages (`ResearchProgress::recipe`) has the card of
//! [`super::research_steps`] in the same frame, over the same log.
//!
//! A `/research deck` run draws the same card over its fixed stage list
//! ([`DeckTracker`]), so one run is one shape whichever command started it.
//!
//! Dependencies: `codemason-app-core` (the trackers) and this crate's Material
//! components, palette, metrics and icons.
//!
//! [`TranscriptBlock::ResearchRun`]:
//! codemason_app_core::message_blocks::TranscriptBlock::ResearchRun

use std::path::Path;
use std::time::Instant;

use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::deck_progress::{DeckStepStatus, DeckTracker};
use codemason_app_core::research_progress::{
    ResearchKind, ResearchProgress, SessionPhase, StepStatus, is_table_row,
};
use egui::{RichText, Role, Sense, WidgetInfo};
use egui_commonmark::CommonMarkCache;

pub use super::research_steps::{
    ANSWER_WORD, OPEN_COMPARISON_LABEL, OPEN_NEWSLETTER_LABEL, SCHEDULE_LABEL, STOPPED_WORD,
    now_line, step_line,
};
use crate::dialogs::research_review::clock_text;
use crate::icons::{Icon, icon_label};
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::focusable_small_button;
use crate::material::card::{CardKind, card_frame};
use crate::material::feedback::{circular_progress_sized, error_banner, linear_progress};
use crate::material::icon_button::{IconButtonKind, icon_button_dense};
use crate::material::label_large;
use crate::material::list::{Disclosure, dense_item};
use crate::material::stepper::{Step, StepState, stepper};
use crate::material::strip::{Weight, line};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// What a run's card puts before the run's own name, so one line of a long
/// transcript says both what the card is and which run it belongs to
/// (`Codemason Research Tool: rust-async`).
///
/// The card's accessible name is the same string as the headline it draws, so
/// the label a screen reader announces contains the text on screen
/// (WCAG 2.5.3, label in name).
pub const TOOL_LABEL: &str = "Codemason Research Tool:";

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

/// The word a cancelled run's badge carries.
pub const CANCELLED_WORD: &str = "Cancelled";

/// Accessible name and hover text of a running card's Stop button.
pub const STOP_LABEL: &str = "Stop this research run";

/// Label of a finished card's button that opens the report (R-31).
pub const OPEN_REPORT_LABEL: &str = "Open report";

/// Label of a finished card's button that builds a diff deck (R-31).
pub const BUILD_DECK_LABEL: &str = "Build deck";

/// Label of a finished card's button that opens the item's folder (R-31).
pub const OPEN_FOLDER_LABEL: &str = "Open folder";

/// Label of a failed card's button that re-runs its command (R-31).
pub const RETRY_LABEL: &str = "Retry";

/// Label of a stopped or failed run card's button that continues its item,
/// as `/research continue <name>` does (R-55).
pub const CONTINUE_LABEL: &str = "Continue";

/// Label of a waiting card's button that opens the list to check.
pub const REVIEW_LIST_LABEL: &str = "Review list";

/// The word a running card's badge carries while its list waits.
pub const WAITING_WORD: &str = "Waiting for your check";

/// Label of a failed card's button that copies the error (R-31).
pub const COPY_ERROR_LABEL: &str = "Copy error";

/// What the activity line says before the run has reported a step.
pub const STARTING: &str = "Starting";

/// Size of the header's marker, in points.
pub(super) const MARKER: f32 = 16.0;

/// Tallest the opened log may grow before it scrolls, in points.
const LOG_MAX_HEIGHT: f32 = 160.0;

/// The phases a run reports, in the order they happen
/// (`codemason_research::session::SessionPhase::as_str`).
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
    /// The run was stopped by the reader (R-20).
    Cancelled,
}

/// What the reader asked of a run's card this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardAction {
    /// Stop the running run (R-20).
    Stop,
    /// Open the list the run waits for the reader to check.
    ReviewList,
    /// Open the finished run's report in the viewer (R-31).
    OpenReport,
    /// Open the finished comparison.
    OpenComparison,
    /// Open the newsletter that the finished run of a tracker wrote.
    OpenNewsletter,
    /// Open the form that runs the tracker on a schedule.
    Schedule,
    /// Build a diff deck for the finished run's item (R-31).
    BuildDeck,
    /// Open the run's item folder in the system file manager (R-31).
    OpenFolder,
    /// Re-run the failed run's recorded command (R-31).
    Retry,
    /// Continue the stopped or failed run's item (R-55).
    Continue,
    /// Copy the failed run's error, in full (R-31).
    CopyError(String),
}

/// One phase of a research run, as the rail and the activity line see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseRow {
    /// The phase's name, as `SessionPhase::as_str` spells it.
    pub phase: &'static str,
    /// Where the phase is on the rail.
    pub state: StepState,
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
/// last step is an error, [`Outcome::Cancelled`] when it ended on the
/// finalize-phase skip a cancel publishes, and [`Outcome::Complete`]
/// otherwise.
#[must_use]
pub fn outcome(progress: &ResearchProgress) -> Outcome {
    if progress.is_running() {
        return Outcome::Running;
    }
    if let Some(deck) = &progress.deck {
        return if deck.failure.is_some() {
            Outcome::Failed
        } else if deck.cancelled {
            Outcome::Cancelled
        } else {
            Outcome::Complete
        };
    }
    match progress.steps.last() {
        Some(step) if step.status == StepStatus::Error => Outcome::Failed,
        Some(step)
            if step.status == StepStatus::Skipped
                && step.phase == SessionPhase::Finalize.as_str() =>
        {
            Outcome::Cancelled
        }
        _ => Outcome::Complete,
    }
}

/// The phase rail of a research run: the phases its steps named, in
/// [`PHASE_ORDER`], each drawn in the state the run has left it in.
///
/// Grouping is what turns seventeen pipeline steps into the phases they belong
/// to. A phase the run never named is left out rather than drawn pending, so
/// the rail is as long as the run, not as long as the pipeline could be.
///
/// A phase a run reports as started is not always reported finished -
/// `/research` starts Setup and stores its configuration separately, then
/// starts Web - so only the newest open phase is drawn current and the ones the
/// run has moved past are drawn finished (see `settle_open_states`).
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
    // Each phase, the last status reported for it, and the index of that report
    // - the report order is what says which open phase the run is actually in.
    let mut grouped: Vec<(&'static str, StepStatus, usize)> = Vec::new();
    // A sub-step (the topic's decomposition) leaves its phase as it was, so
    // the rail and the progress line stay on the web phase while it searches.
    for (index, step) in progress
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.reports_phase_state())
    {
        match grouped
            .iter_mut()
            .find(|(phase, _, _)| *phase == step.phase)
        {
            Some((_, status, last)) => {
                *status = step.status;
                *last = index;
            }
            None => grouped.push((step.phase, step.status, index)),
        }
    }
    grouped.sort_by_key(|(phase, _, _)| {
        PHASE_ORDER
            .iter()
            .position(|ordered| ordered == phase)
            .unwrap_or(PHASE_ORDER.len())
    });
    let current = grouped
        .iter()
        .enumerate()
        .filter(|(_, (_, status, _))| *status == StepStatus::Started)
        .max_by_key(|(_, (_, _, last))| *last)
        .map(|(position, _)| position);
    let mut states: Vec<StepState> = grouped
        .iter()
        .map(|(_, status, _)| step_state(*status))
        .collect();
    settle_open_states(&mut states, progress.is_running(), current);
    grouped
        .iter()
        .zip(states)
        .map(|((phase, _, _), state)| PhaseRow { phase, state })
        .collect()
}

/// The rail state a step status maps to, before [`settle_open_states`] decides
/// which open step is the current one.
fn step_state(status: StepStatus) -> StepState {
    match status {
        StepStatus::Started => StepState::Current,
        StepStatus::Done => StepState::Done,
        StepStatus::Error => StepState::Failed,
        StepStatus::Excluded | StepStatus::Skipped => StepState::Skipped,
    }
}

/// The rail state a deck stage status maps to, with [`step_state`]'s rule for a
/// stage a stopped run never finished.
fn stage_state(status: DeckStepStatus) -> StepState {
    match status {
        DeckStepStatus::Started => StepState::Current,
        DeckStepStatus::Done => StepState::Done,
        DeckStepStatus::Skipped => StepState::Skipped,
    }
}

/// Leave one step marked current: the newest open one, and only while the run
/// is going.
///
/// A run reports a step as started and does not always report it finished, and
/// gathering phases can overlap, so a naive mapping leaves several steps current
/// at once. That draws a ring round a phase the run has left behind and - since
/// the labels are painted, not widgets, and the rail speaks as one node - makes
/// [`crate::material::stepper::accessible_label`] announce the first of them, so
/// a screen-reader user is told the run is in Setup while it synthesises. The
/// step the run is in is the newest one it has started; the ones it has moved
/// past are drawn finished, because the pipeline did move past them.
///
/// A stopped run marks nothing current: a node that keeps turning on a finished
/// card would say the run is still going.
///
/// # Arguments
///
/// * `states` - the rail's states, in rail order, each already mapped from its
///   status.
/// * `running` - whether the run is still going.
/// * `current` - the position in `states` of the newest open step.
fn settle_open_states(states: &mut [StepState], running: bool, current: Option<usize>) {
    for (index, state) in states.iter_mut().enumerate() {
        if *state != StepState::Current {
            continue;
        }
        *state = if !running {
            StepState::Pending
        } else if current == Some(index) {
            StepState::Current
        } else {
            StepState::Done
        };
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

/// The phases a tiered run goes through, in order: the denominator of
/// [`progress_line`]'s `phase n/m` for a run that is not a supervisor run.
const TIERED_PHASES: &[&str] = &[
    "setup",
    "web",
    "local",
    "specs",
    "synthesize",
    "assemble",
    "finalize",
];

/// The phases a supervisor run goes through, in order.
const SUPERVISOR_PHASES: &[&str] = &[
    "setup",
    "supervisor_plan",
    "supervisor_delegate",
    "supervisor_synthesize",
    "supervisor_finalize",
];

/// How far a running card's run has got, in one line (R-30):
/// `phase 2/7 - 12/20 queries - 3m12s`.
///
/// The phase is the rail's current node counted along the phases the run's
/// mode goes through, not along the rail (which only lists the phases reported
/// so far, so its length would grow with the count). The query part is left
/// out until the topic has been decomposed, and the phase part until a phase
/// has started.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
/// * `now` - the instant the elapsed time is measured to.
///
/// # Returns
///
/// The parts that are known, joined by ` - `; the elapsed time always.
#[must_use]
pub fn progress_line(progress: &ResearchProgress, now: Instant) -> String {
    let mut parts = Vec::new();
    let supervisor = progress
        .steps
        .iter()
        .any(|step| step.phase.starts_with("supervisor_"));
    let track = if supervisor {
        SUPERVISOR_PHASES
    } else {
        TIERED_PHASES
    };
    let current = phase_rows(progress)
        .into_iter()
        .rfind(|row| row.state == StepState::Current)
        .and_then(|row| track.iter().position(|phase| *phase == row.phase));
    if let Some(index) = current {
        parts.push(format!("phase {}/{}", index + 1, track.len()));
    }
    if let Some(total) = progress.queries_total {
        parts.push(format!(
            "{}/{total} queries",
            progress.queries_done.min(total)
        ));
    }
    let secs = now.saturating_duration_since(progress.started_at).as_secs();
    parts.push(if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    });
    parts.join(" - ")
}

/// Draw one of the card's action buttons and report whether it was pressed.
///
/// The button takes the keyboard focus, so a reader can reach it with `Tab`
/// and press it with `Enter` or `Space`, and is registered with
/// [`crate::panels::keyboard_owner`] so that `Enter` presses it instead of
/// also sending the prompt's draft.
pub(super) fn card_button(ui: &mut egui::Ui, palette: &Palette, label: &str) -> bool {
    let button = focusable_small_button(ui, palette, label, None);
    crate::panels::keyboard_owner::register(ui.ctx(), button.id);
    button.clicked()
}

/// The suffix that makes a count read as English.
pub(super) fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// The run's whole record, as the card's disclosure lists it: the progress
/// message's own body, its header line aside (the card's header replaces that).
///
/// The bands above the disclosure condense the run; this does not condense
/// anything. It is the text the message holds - every step's status icon, the
/// continuation lines of a multi-line detail, the resolved options and the final
/// totals - because a summary that dropped them would replace the record rather
/// than stand in front of it. Both trackers render it, so a `/research deck`
/// run's stages keep their own statuses too.
fn record(progress: &ResearchProgress) -> String {
    RECORD_BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    match progress.render_card().split_once('\n') {
        Some((_, body)) => body.to_string(),
        None => String::new(),
    }
}

/// How many times a card's log text has been built in this process, for
/// tests that check a collapsed log is not built (R-26).
static RECORD_BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The number of card log texts built so far (see [`RECORD_BUILDS`]).
#[doc(hidden)]
#[must_use]
pub fn record_builds() -> usize {
    RECORD_BUILDS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Draw `record` in the opened disclosure, one line each.
///
/// A line is cut at the card's edge like every other line in the card, and its
/// whole text is on hover: the record is reachable without widening the window.
/// A run of markdown table rows (a step's per-engine counts) is drawn as one
/// table by the transcript's markdown renderer instead, scrolling sideways when
/// it is wider than the card, because a table read one cut line at a time is
/// unreadable.
///
/// # Arguments
///
/// * `ui` - the opened disclosure.
/// * `palette` - the colours to draw with.
/// * `markdown` - the transcript's markdown cache.
/// * `root` - the folder a relative path in the record is read from.
/// * `record` - the run's log ([`record`]).
fn show_record(
    ui: &mut egui::Ui,
    palette: &Palette,
    markdown: &mut CommonMarkCache,
    root: &Path,
    record: &str,
) {
    let mut table: Vec<&str> = Vec::new();
    let mut tables = 0usize;
    let mut flush = |ui: &mut egui::Ui, table: &mut Vec<&str>| {
        if table.is_empty() {
            return;
        }
        let text = table
            .iter()
            .map(|row| row.trim())
            .collect::<Vec<_>>()
            .join("\n");
        table.clear();
        egui::ScrollArea::horizontal()
            .id_salt(("research_record_table", tables))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                crate::panels::messages::markdown_document(ui, markdown, &text, root);
            });
        tables += 1;
    };
    for text in record.trim_end().lines() {
        if is_table_row(text) {
            table.push(text);
            continue;
        }
        flush(ui, &mut table);
        line(
            ui,
            palette,
            text,
            text_size::SMALL,
            rgb(palette.m3.on_surface_variant),
            Weight::Regular,
        );
    }
    flush(ui, &mut table);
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
/// * `review` - the run's list, while the run waits for it to be checked.
/// * `markdown` - the transcript's markdown cache, which draws a table in the
///   run's log.
/// * `root` - the folder a relative path in the log is read from.
///
/// # Returns
///
/// The action the reader chose on the card this frame, if any: Stop while it
/// runs, the next steps once it has stopped (R-31).
pub fn run_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    review: Option<&PendingReview>,
    markdown: &mut CommonMarkCache,
    root: &Path,
) -> Option<CardAction> {
    run_ui_at(
        ui,
        palette,
        progress,
        review,
        markdown,
        root,
        Instant::now(),
    )
}

/// [`run_ui`] as it is at `now`.
#[doc(hidden)]
pub fn run_ui_at(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    review: Option<&PendingReview>,
    markdown: &mut CommonMarkCache,
    root: &Path,
    now: Instant,
) -> Option<CardAction> {
    let outcome = outcome(progress);
    let mut stop = false;
    let mut action = None;
    let frame = card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = space::SM;
        if let (Some(recipe), None) = (&progress.recipe, &progress.deck) {
            ui.spacing_mut().item_spacing.y = space::XS;
            action =
                super::research_steps::body(ui, palette, progress, recipe, outcome, review, now);
            review_row(ui, palette, outcome, review, now, &mut action);
            let lines = progress.steps.len() + progress.notes.len();
            log(ui, palette, &progress.name, lines, "log line", |ui| {
                show_record(ui, palette, markdown, root, &record(progress));
            });
            return;
        }
        stop = header(ui, palette, progress, outcome, review.is_some());
        if outcome == Outcome::Running && progress.deck.is_none() {
            line(
                ui,
                palette,
                &progress_line(progress, now),
                text_size::SMALL,
                rgb(palette.m3.on_surface_variant),
                Weight::Regular,
            );
            // The elapsed time is stated in seconds.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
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
            Some(deck) => deck_body(ui, palette, progress, deck, outcome, markdown, root),
            None => research_body(ui, palette, progress, outcome, markdown, root),
        }
        action = next_steps(ui, palette, progress, outcome);
        review_row(ui, palette, outcome, review, now, &mut action);
    });
    let response = ui.interact(
        frame.response.rect,
        ui.scope_id().with(("research_run", &progress.name)),
        Sense::hover(),
    );
    let name = headline(progress);
    response.widget_info(|| WidgetInfo::labeled(Role::Group, true, &name));
    if stop { Some(CardAction::Stop) } else { action }
}

/// While the run waits for its list to be checked: the button that opens the
/// list, and the time that is left.
fn review_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    outcome: Outcome,
    review: Option<&PendingReview>,
    now: Instant,
    action: &mut Option<CardAction>,
) {
    let Some(review) = review.filter(|_| outcome == Outcome::Running) else {
        return;
    };
    ui.horizontal(|ui| {
        if card_button(ui, palette, REVIEW_LIST_LABEL) {
            *action = Some(CardAction::ReviewList);
        }
        line(
            ui,
            palette,
            &clock_text(review, now),
            text_size::SMALL,
            rgb(palette.m3.on_surface_variant),
            Weight::Regular,
        );
    });
}

/// The failed run's error, in full: a deck run's failure reason, or the detail
/// of the error step a session run ended on.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// The error text, or `None` when the run did not end on an error.
#[must_use]
pub fn failure_reason(progress: &ResearchProgress) -> Option<String> {
    if let Some(deck) = &progress.deck {
        return deck.failure.clone();
    }
    progress
        .steps
        .last()
        .filter(|step| step.status == StepStatus::Error)
        .map(|step| step.detail.clone())
}

/// Whether a failed card can offer Retry: its recorded command is a
/// `/research` command, which is what a card can replay.
#[must_use]
pub fn can_retry(progress: &ResearchProgress) -> bool {
    progress
        .invocation
        .as_deref()
        .is_some_and(|line| line.trim_start().starts_with("/research "))
}

/// Whether a stopped or failed card can continue its item (R-55): only a run
/// that works on an item (create, continue, update) left one to continue, and
/// only a report picks up where it stopped.
///
/// # Arguments
///
/// * `progress` - the card's run.
#[must_use]
pub fn can_continue(progress: &ResearchProgress) -> bool {
    match progress.kind {
        ResearchKind::Report => {}
        ResearchKind::Compare | ResearchKind::Track => return false,
    }
    progress.invocation.as_deref().is_some_and(|line| {
        let line = line.trim_start();
        [
            "/research create ",
            "/research continue ",
            "/research update ",
        ]
        .iter()
        .any(|verb| line.starts_with(verb))
    })
}

/// The buttons a stopped card offers (R-31): a finished run's next steps, or a
/// failed run's error in full with Retry, Continue and Copy error. A cancelled
/// run offers Continue (R-55).
///
/// A running card offers none here (its Stop is in its header).
fn next_steps(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    outcome: Outcome,
) -> Option<CardAction> {
    let mut action = None;
    match outcome {
        Outcome::Running => {}
        Outcome::Cancelled => {
            if can_continue(progress) {
                ui.horizontal_wrapped(|ui| {
                    if card_button(ui, palette, CONTINUE_LABEL) {
                        action = Some(CardAction::Continue);
                    }
                });
            }
        }
        Outcome::Complete => {
            ui.horizontal_wrapped(|ui| {
                if progress.deck.is_none() {
                    if card_button(ui, palette, OPEN_REPORT_LABEL) {
                        action = Some(CardAction::OpenReport);
                    }
                    if card_button(ui, palette, BUILD_DECK_LABEL) {
                        action = Some(CardAction::BuildDeck);
                    }
                }
                if card_button(ui, palette, OPEN_FOLDER_LABEL) {
                    action = Some(CardAction::OpenFolder);
                }
            });
        }
        Outcome::Failed => {
            let reason = failure_reason(progress).unwrap_or_else(|| FAILED_WORD.to_string());
            error_banner(ui, palette, &reason, |ui| {
                if can_retry(progress) && card_button(ui, palette, RETRY_LABEL) {
                    action = Some(CardAction::Retry);
                }
                if can_continue(progress) && card_button(ui, palette, CONTINUE_LABEL) {
                    action = Some(CardAction::Continue);
                }
                if card_button(ui, palette, COPY_ERROR_LABEL) {
                    action = Some(CardAction::CopyError(reason.clone()));
                }
            });
        }
    }
    action
}

/// The words the card's headline draws, and the accessible name it carries.
///
/// # Arguments
///
/// * `progress` - the run's live tracker.
///
/// # Returns
///
/// `Codemason Research Tool: <name>` for the run, or its type and name when it
/// reports its stages.
fn headline(progress: &ResearchProgress) -> String {
    if progress.recipe.is_some() && progress.deck.is_none() {
        return super::research_steps::heading(progress);
    }
    format!("{TOOL_LABEL} {}", progress.name)
}

/// The card's first row: a marker, the run's name and, once it has stopped, the
/// word that says how it ended; while it runs, a Stop button at the end.
///
/// A running card carries no badge, because the marker turns and a word beside
/// it would say the same thing twice, unless the run is `waiting` for the
/// reader.
///
/// # Returns
///
/// `true` when the reader pressed Stop this frame.
fn header(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    outcome: Outcome,
    waiting: bool,
) -> bool {
    ui.horizontal(|ui| {
        marker(ui, palette, outcome);
        ui.add_space(space::SM);
        ui.label(
            RichText::new(headline(progress))
                .font(label_large(ui.ctx()))
                .color(rgb(palette.m3.on_surface)),
        );
        if let Some((tone, word)) = state_badge(outcome, waiting) {
            ui.add_space(space::SM);
            badge(ui, palette, tone, word);
        }
        outcome == Outcome::Running
            && ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    icon_button_dense(
                        ui,
                        palette,
                        IconButtonKind::Standard,
                        Icon::Stop,
                        STOP_LABEL,
                        None,
                    )
                    .clicked()
                })
                .inner
    })
    .inner
}

/// The turning marker while a run is going, and the mark it ended on.
pub(super) fn marker(ui: &mut egui::Ui, palette: &Palette, outcome: Outcome) {
    match outcome {
        Outcome::Running => {
            circular_progress_sized(ui, palette, MARKER, RUNNING_LABEL);
        }
        Outcome::Complete => {
            ui.label(icon_label(
                ui.ctx(),
                Icon::Check,
                MARKER,
                marker_colour(outcome, palette),
            ));
        }
        Outcome::Failed => {
            ui.label(icon_label(
                ui.ctx(),
                Icon::Cross,
                MARKER,
                marker_colour(outcome, palette),
            ));
        }
        Outcome::Cancelled => {
            ui.label(icon_label(
                ui.ctx(),
                Icon::Stop,
                MARKER,
                marker_colour(outcome, palette),
            ));
        }
    }
}

/// The colour a card's marker is drawn in (R-42).
///
/// A failed run's cross is `error` and a cancelled or running run's mark is
/// `on_surface_variant`, the theme's Material roles. A finished run's check is
/// the palette's `success` green, as the badge beside it has the success
/// container: no Material role means success, and `tertiary` is pink in the light
/// theme, which reads as an error.
///
/// # Arguments
///
/// * `outcome` - how the run stands.
/// * `palette` - the colours.
#[must_use]
pub fn marker_colour(outcome: Outcome, palette: &Palette) -> egui::Color32 {
    let m3 = &palette.m3;
    match outcome {
        Outcome::Complete => palette.success,
        Outcome::Failed => rgb(m3.error),
        Outcome::Running | Outcome::Cancelled => rgb(m3.on_surface_variant),
    }
}

/// The badge a stopped run, or one `waiting` for the reader, carries.
fn state_badge(outcome: Outcome, waiting: bool) -> Option<(BadgeTone, &'static str)> {
    match outcome {
        Outcome::Running if waiting => Some((BadgeTone::Primary, WAITING_WORD)),
        Outcome::Running => None,
        Outcome::Complete => Some((BadgeTone::Success, COMPLETE_WORD)),
        Outcome::Failed => Some((BadgeTone::Error, FAILED_WORD)),
        Outcome::Cancelled => Some((BadgeTone::Secondary, CANCELLED_WORD)),
    }
}

/// A research run's rail, activity, counters, deadline bar and log.
///
/// # Arguments
///
/// * `ui` - the card's body.
/// * `palette` - the colours to draw with.
/// * `progress` - the run's live tracker.
/// * `outcome` - how the run ended, or that it has not.
/// * `markdown` - the transcript's markdown cache.
/// * `root` - the folder a relative path in the log is read from.
fn research_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    outcome: Outcome,
    markdown: &mut CommonMarkCache,
    root: &Path,
) {
    // The rail, the activity and the counts are drawn while the run goes too
    // (R-30), so the card says where a long run has got, not only that it is
    // going.
    let rows = phase_rows(progress);
    let steps: Vec<Step<'_>> = rows
        .iter()
        .map(|row| Step::new(phase_title(row.phase), row.state))
        .collect();
    if !steps.is_empty() {
        stepper(ui, palette, &steps, PHASES_LABEL);
    }
    ui.add_space(space::XS);
    activity_and_counts(ui, palette, progress, outcome);
    deadline(ui, palette, progress);
    log(
        ui,
        palette,
        &progress.name,
        progress.steps.len() + progress.notes.len(),
        "step",
        // Built only while the log is open (R-26): a collapsed card no
        // longer renders the whole tracker on every frame.
        |ui| {
            show_record(ui, palette, markdown, root, &record(progress));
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
    markdown: &mut CommonMarkCache,
    root: &Path,
) {
    let running = outcome == Outcome::Running;
    // As for a session run, a deck run's rail and counts are drawn while it
    // runs and after (R-30); its failure reason whenever there is one.
    let mut states: Vec<StepState> = deck
        .rows
        .iter()
        .map(|row| stage_state(row.status))
        .collect();
    // The stage the run is in is the last one it started; a deck run walks its
    // fixed list in order, so the newest start is the last one reported.
    let current = deck
        .rows
        .iter()
        .rposition(|row| row.status == DeckStepStatus::Started);
    settle_open_states(&mut states, running, current);
    let steps: Vec<Step<'_>> = deck
        .rows
        .iter()
        .zip(states)
        .map(|(row, state)| Step::new(row.stage.label(), state))
        .collect();
    if !steps.is_empty() {
        stepper(ui, palette, &steps, STAGES_LABEL);
    }
    ui.add_space(space::XS);
    // A failure is stated in full by the card's error banner (R-31), never as
    // `palette.error` text, which the module's colour rule forbids.
    activity_and_counts(ui, palette, progress, outcome);
    log(
        ui,
        palette,
        &progress.name,
        deck.rows.len(),
        "stage",
        // Built only while the log is open (R-26): a collapsed card no
        // longer renders the whole tracker on every frame.
        |ui| {
            show_record(ui, palette, markdown, root, &record(progress));
        },
    );
}

/// The activity line and, beside it, the counts that are not zero.
///
/// A failed run's last activity is its error, which the error banner states in
/// full, so the activity line is left out rather than drawn twice, once cut.
fn activity_and_counts(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    outcome: Outcome,
) {
    if outcome != Outcome::Failed {
        line(
            ui,
            palette,
            &activity(progress),
            text_size::BODY,
            rgb(palette.m3.on_surface),
            Weight::Regular,
        );
    }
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

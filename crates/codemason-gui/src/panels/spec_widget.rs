//! The inline spec-progress card: a `/spec impl` run drawn as one card in the
//! transcript of the session running it.
//!
//! # Why a card
//!
//! A run drives one agent turn per task, and app-core used to publish a
//! message per task (`[ok] Task **T-001** completed (1/5). Next: **T-002**.`).
//! Five tasks meant five assistant messages, each restating what the previous
//! one said plus one line, and the reader had to count them to know how far the
//! run had come. The card replaces all of it: one card, whose bar and rows move
//! as the run advances, drawn where the run was asked for.
//!
//! # What it shows
//!
//! ```text
//! Spec progress   [3 of 5]                              my-spec
//! [############------------------]
//! | T-001  Parse PLAN.md                          done  |
//! | T-002  Scaffold the module                    done  |
//! | T-003  Write the widget                    running  |
//! | T-004  Tests                               pending  |
//! + 1 more task                                          |
//! ```
//!
//! * The badge carries the rank, the bar the share of finished tasks.
//! * A row's swatch carries its state - green finished, orange running, muted
//!   not reached - so the state is read from colour and position, not from a
//!   bracket token the reader has to decode.
//! * At most [`TASKS_MAX_ROWS`] task rows are drawn, in a window that keeps the
//!   running task in view, and the rows either side of the window are counted in
//!   one fold row each. A run of forty tasks stays as tall as a run of five.
//!
//! A run that has ended is drawn by [`settled_ui`] as one line saying how it
//! ended, so the transcript keeps a trace of the run without repeating it.
//!
//! A run that was *halted* is drawn by the same card as a running one, with a
//! [`SPEC_HALTED_NOTE`] line under its bar. Stop keeps the run - and the driver
//! `/resume` needs - in place, but nothing executes meanwhile, so the task the
//! run stopped at reads `paused` in a resting swatch rather than `running` in a
//! progress one. A card that said `running` indefinitely would describe a task
//! no thread is doing.
//!
//! Nothing here responds to a click: the card reports, it does not drive the
//! run. Stopping or retrying a run is a separate control with its own
//! permission story.
//!
//! Dependencies: `egui`, `codemason-app-core`'s block types, and this crate's
//! `material`, `metrics` and `palette`.

use codemason_app_core::app::SpecOutcome;
use codemason_app_core::message_blocks::{
    SPEC_CONVERGE_HINT, SPEC_HALTED_NOTE, SpecTaskRow, SpecTaskState,
};
use egui::{Align, Color32, Layout, RichText};

use crate::material::badge::{BadgeTone, badge};
use crate::material::card::{CardKind, card_frame};
use crate::material::feedback::{STACKED_TRACK_HEIGHT, stacked_progress};
use crate::material::list::{DENSE_HEIGHT, Disclosure, HEADLINE_INDENT, dense_item};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// The running card's kicker line, which also names the bar for assistive
/// technology.
pub const SPEC_PROGRESS_LABEL: &str = "Spec progress";

/// The settled record's kicker line.
pub const SPEC_SETTLED_LABEL: &str = "Spec run finished";

/// How many task rows a card draws, before either fold row.
///
/// A run's plan can be forty tasks long; the card is a progress indicator, not
/// the plan (which the run's own summary message already lists), so it draws a
/// window around the running task and counts the rest.
pub const TASKS_MAX_ROWS: usize = 5;

/// Width of a card's border, in points. `card_frame` strokes at 1 and egui grows
/// a stroked frame by one stroke width in all, which an estimate must include.
const CARD_STROKE: f32 = 1.0;

/// Padding inside a card, in points: the Material card's own.
fn padding() -> f32 {
    f32::from(crate::material::card::PADDING)
}

/// What [`running_ui`] draws.
#[derive(Debug, Clone, Copy)]
pub struct SpecBlock<'a> {
    /// The spec being implemented.
    pub spec_id: &'a str,
    /// The run's tasks, in execution order.
    pub tasks: &'a [SpecTaskRow],
    /// 1-based rank of the task being worked on.
    pub current_rank: usize,
    /// How many tasks the run executes.
    pub total: usize,
    /// Whether the session is halted, so the run is paused rather than
    /// executing: Stop keeps the driver `/resume` continues it from, but the
    /// task it stopped at is not running.
    pub halted: bool,
}

impl SpecBlock<'_> {
    /// How many of the run's tasks have finished.
    ///
    /// # Returns
    ///
    /// The count of [`SpecTaskState::Done`] rows.
    fn done(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.state == SpecTaskState::Done)
            .count()
    }

    /// The slice of `tasks` the card draws: all of them when they fit in
    /// [`TASKS_MAX_ROWS`], otherwise a window that keeps the running task two
    /// rows from its top so the reader sees what just finished and what is
    /// coming.
    ///
    /// # Returns
    ///
    /// `(start, end)`, the half-open range of task indices to draw.
    fn window(&self) -> (usize, usize) {
        let count = self.tasks.len();
        if count <= TASKS_MAX_ROWS {
            return (0, count);
        }
        let current = self.current_rank.saturating_sub(1).min(count - 1);
        let start = current
            .saturating_sub(TASKS_MAX_ROWS - 2)
            .min(count - TASKS_MAX_ROWS);
        (start, start + TASKS_MAX_ROWS)
    }

    /// How many fold rows the card draws: one for the tasks before the window
    /// and one for the tasks after it.
    ///
    /// # Returns
    ///
    /// `0`, `1` or `2`.
    fn fold_rows(&self) -> usize {
        let (start, end) = self.window();
        usize::from(start > 0) + usize::from(end < self.tasks.len())
    }
}

/// What [`settled_ui`] draws.
#[derive(Debug, Clone, Copy)]
pub struct SettledSpecBlock<'a> {
    /// The spec the run implemented.
    pub spec_id: &'a str,
    /// How many tasks completed.
    pub done: usize,
    /// How many tasks the run meant to execute.
    pub total: usize,
    /// How the run ended.
    pub outcome: &'a SpecOutcome,
}

/// Draw a run in progress.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `block` - the run to draw.
pub fn running_ui(ui: &mut egui::Ui, palette: &Palette, block: &SpecBlock<'_>) {
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(SPEC_PROGRESS_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant))
                    .strong(),
            );
            badge(
                ui,
                palette,
                // The rank badge is the card's "underway" mark; a halted run is
                // not underway, and its note below names what it is waiting for.
                if block.halted {
                    BadgeTone::Neutral
                } else {
                    BadgeTone::Progress
                },
                &format!("{} of {}", block.current_rank.max(1), block.total),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(block.spec_id)
                        .size(text_size::SMALL)
                        .color(rgb(palette.m3.on_surface)),
                );
            });
        });
        ui.add_space(space::XS);
        let done = block.done();
        let fraction = if block.total == 0 {
            0.0
        } else {
            done as f32 / block.total as f32
        };
        stacked_progress(
            ui,
            palette,
            &[(fraction, palette.success)],
            &format!(
                "{SPEC_PROGRESS_LABEL}: {done} of {} tasks done",
                block.total
            ),
        );
        if block.halted {
            ui.add_space(space::XS);
            ui.label(
                RichText::new(SPEC_HALTED_NOTE)
                    .size(text_size::SMALL + 1.0)
                    .color(rgb(palette.m3.on_surface_variant)),
            );
        }
        ui.add_space(space::SM);
        let (start, end) = block.window();
        if start > 0 {
            fold_row(
                ui,
                palette,
                &counted(start, "earlier task", "earlier tasks"),
            );
        }
        for task in &block.tasks[start..end] {
            // A halted run's current task is paused, not running: the word and
            // the swatch are the two things that said otherwise.
            let word = if block.halted {
                task.state.paused_label()
            } else {
                task.state.label()
            };
            dense_item(
                ui,
                palette,
                0.0,
                Disclosure::None,
                Some(state_colour(palette, task.state, block.halted)),
                &headline(task),
                &[word],
            );
        }
        let after = block.tasks.len() - end;
        if after > 0 {
            fold_row(ui, palette, &counted(after, "more task", "more tasks"));
        }
    });
}

/// Draw a run that has ended.
///
/// The record names the outcome and how many tasks completed, and carries the
/// outcome's note - the status a spec was left at, what stopped the run, or,
/// for a run that implemented every task, the `/spec converge` next step.
/// Nothing on it responds to a click.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `block` - the run's record.
pub fn settled_ui(ui: &mut egui::Ui, palette: &Palette, block: &SettledSpecBlock<'_>) {
    card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(SPEC_SETTLED_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant))
                    .strong(),
            );
            badge(
                ui,
                palette,
                outcome_tone(block.outcome),
                outcome_word(block.outcome),
            );
            ui.label(
                RichText::new(block.spec_id)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(count_label(block.done, block.total))
                        .size(text_size::SMALL)
                        .color(rgb(palette.m3.on_surface_variant)),
                );
            });
        });
        let note = match block.outcome {
            SpecOutcome::LeftAs(note) | SpecOutcome::Stopped(note) => note.as_str(),
            SpecOutcome::Implemented => SPEC_CONVERGE_HINT,
        };
        ui.add_space(space::XS);
        ui.label(
            RichText::new(note)
                .size(text_size::SMALL + 1.0)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    });
}

/// The height [`running_ui`] draws at, in points: the card's padding and border,
/// the kicker row, the bar, and one dense row per task and fold row.
///
/// The estimate only has to be close: the card is measured once it is laid out,
/// and the transcript keeps that height from then on.
///
/// # Arguments
///
/// * `block` - the run to be drawn.
/// * `row_height` - the height of one row of label text in the current style.
///
/// # Returns
///
/// The height the card is expected to take.
#[must_use]
pub fn card_height(block: &SpecBlock<'_>, row_height: f32) -> f32 {
    let (start, end) = block.window();
    let rows = (end - start + block.fold_rows()) as f32;
    // A halted run's note sits between the bar and the rows.
    let note = if block.halted {
        space::XS + row_height
    } else {
        0.0
    };
    let head = kicker_height(row_height) + space::XS + STACKED_TRACK_HEIGHT + note + space::SM;
    CARD_STROKE.mul_add(
        2.0,
        padding().mul_add(2.0, rows.mul_add(DENSE_HEIGHT, head)),
    )
}

/// The height [`settled_ui`] draws at, in points: the card's padding and border,
/// the kicker row and, for an outcome that carries a note, the note's row.
///
/// # Arguments
///
/// * `outcome` - how the run ended, which decides whether there is a note.
/// * `row_height` - the height of one row of label text in the current style.
///
/// # Returns
///
/// The height the record is expected to take.
#[must_use]
pub fn settled_height(outcome: &SpecOutcome, row_height: f32) -> f32 {
    // Every outcome draws one note line: its own note, or the converge hint.
    let note = match outcome {
        SpecOutcome::Implemented | SpecOutcome::LeftAs(_) | SpecOutcome::Stopped(_) => {
            space::XS + row_height
        }
    };
    CARD_STROKE.mul_add(
        2.0,
        padding().mul_add(2.0, kicker_height(row_height) + note),
    )
}

/// The height of the kicker row: the label's line, or the badge when that is
/// taller.
fn kicker_height(row_height: f32) -> f32 {
    row_height.max(crate::material::badge::HEIGHT)
}

/// The colour of one task's swatch: green once it finished, orange while it
/// runs, and the muted outline until the run reaches it.
///
/// A halted run's current task is drawn in the plain `outline` role instead of
/// the progress colour: nothing is executing, but it still marks where the run
/// stopped - which the lighter `outline_variant` of an unreached task does not.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `state` - where the task stands.
/// * `halted` - whether the session is halted rather than executing.
///
/// # Returns
///
/// The swatch's colour.
fn state_colour(palette: &Palette, state: SpecTaskState, halted: bool) -> Color32 {
    match state {
        SpecTaskState::Done => palette.success,
        SpecTaskState::Current if halted => rgb(palette.m3.outline),
        SpecTaskState::Current => palette.progress,
        SpecTaskState::Pending => rgb(palette.m3.outline_variant),
    }
}

/// A task row's headline: its id and title, or just the id when the runner no
/// longer holds a title for it.
///
/// # Arguments
///
/// * `task` - the task to name.
///
/// # Returns
///
/// The row's text, which is also its accessible name.
fn headline(task: &SpecTaskRow) -> String {
    if task.title.is_empty() {
        task.id.clone()
    } else {
        format!("{} {}", task.id, task.title)
    }
}

/// A fold row: a count of the tasks the window left out, indented under the
/// headline of the rows it stands in for.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `text` - the row's text.
fn fold_row(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(HEADLINE_INDENT);
        ui.label(
            RichText::new(text)
                .size(text_size::SMALL + 1.0)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    });
}

/// `"1 more task"` or `"3 more tasks"`.
///
/// # Arguments
///
/// * `count` - how many tasks the fold row counts.
/// * `one` - the singular noun phrase.
/// * `many` - the plural noun phrase.
///
/// # Returns
///
/// The row's text.
fn counted(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("+ 1 {one}")
    } else {
        format!("+ {count} {many}")
    }
}

/// `"5 of 5 tasks"`.
///
/// # Arguments
///
/// * `done` - how many tasks completed.
/// * `total` - how many the run meant to execute.
///
/// # Returns
///
/// The count's text.
fn count_label(done: usize, total: usize) -> String {
    format!("{done} of {total} tasks")
}

/// The badge tone a run's outcome is shown in: a spec that moved to
/// `implemented` is the positive one, one whose status was left alone is the
/// neutral one, and a run that stopped is the error one.
///
/// # Arguments
///
/// * `outcome` - how the run ended.
///
/// # Returns
///
/// The tone its badge is drawn in.
fn outcome_tone(outcome: &SpecOutcome) -> BadgeTone {
    match outcome {
        SpecOutcome::Implemented => BadgeTone::Success,
        SpecOutcome::LeftAs(_) => BadgeTone::Secondary,
        SpecOutcome::Stopped(_) => BadgeTone::Error,
    }
}

/// The word a run's outcome is badged with.
///
/// # Arguments
///
/// * `outcome` - how the run ended.
///
/// # Returns
///
/// The badge's label; the outcome's own note is drawn under the row, so this
/// stays short enough for a badge.
fn outcome_word(outcome: &SpecOutcome) -> &'static str {
    match outcome {
        SpecOutcome::Implemented => "implemented",
        SpecOutcome::LeftAs(_) => "completed",
        SpecOutcome::Stopped(_) => "stopped",
    }
}

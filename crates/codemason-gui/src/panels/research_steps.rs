//! The card of a research run that reports its stages: a comparison, a tracker
//! or a report ([`RecipeProgress`]). [`super::research_widget`] draws the frame,
//! the log and the cards of all other runs.
//!
//! What the card says comes from the run first and its stages second
//! (`Standing`): the engine ends its stages when it asks the reader something,
//! and the run is alive all the same.
//!
//! - Bars and counts show counted work. There is no percentage and no guessed
//!   time to the end.
//! - A row that failed keeps its reason, and the run goes on.
//! - A run that reports nothing for a while says for how long, and what it waits
//!   for when that is known ([`now_line`]).
//! - A live card asks for one frame a second, and one that has ended for none.
//!
//! Dependencies: `codemason-app-core` (the tracker) and this crate's Material
//! components, palette and metrics.

use std::time::{Duration, Instant};

use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::research_progress::{
    Depth, RecipeProgress, ResearchKind, ResearchProgress, RowView, StageState, StageView, tally,
};
use egui::{Align, Color32, Layout, RichText, Role, Sense, WidgetInfo};

use super::research_widget::{
    BUILD_DECK_LABEL, COMPLETE_WORD, CONTINUE_LABEL, COPY_ERROR_LABEL, CardAction, FAILED_WORD,
    MARKER, OPEN_FOLDER_LABEL, OPEN_REPORT_LABEL, Outcome, RETRY_LABEL, RUNNING_LABEL, STOP_LABEL,
    WAITING_WORD, can_continue, can_retry, card_button, counters, failure_reason, marker, plural,
};
use crate::icons::Icon;
use crate::material::badge::{BadgeTone, badge};
use crate::material::feedback::{
    TRACK_HEIGHT, circular_progress_slow, error_banner, paint_linear_progress, plain_tooltip,
};
use crate::material::icon_button::{DENSE_SIZE, IconButtonKind, icon_button_dense};
use crate::material::stepper::{SIGN_NODE, Step, StepState, paint_sign, stage_rail};
use crate::material::strip::{Weight, line, paragraph};
use crate::material::{elided_galley, label_large};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Label of a finished comparison's button that opens it.
pub const OPEN_COMPARISON_LABEL: &str = "Open comparison";

/// Label of a finished tracker's button that opens its new newsletter.
pub const OPEN_NEWSLETTER_LABEL: &str = "Open newsletter";

/// Label of a finished tracker's button that opens the schedule form.
pub const SCHEDULE_LABEL: &str = "Schedule";

/// The word on the badge of a run that the reader stopped.
pub const STOPPED_WORD: &str = "Stopped";

/// The word on the badge of a run whose question is open.
pub const ANSWER_WORD: &str = "Waiting for your answer";

/// What a run says that has ended its steps and still settles its item.
const ENDING_LINE: &str = "Ending the run";

/// What a run with an open question says of itself.
const ANSWER_LINE: &str = "The run goes on when you answer its question in this conversation.";

/// Accessible name of the rail.
const RAIL_LABEL: &str = "Research steps";

/// The file names of a tracker's newsletters start with this.
const NEWSLETTER_PREFIX: &str = "UPDATE-";

/// Height of a row, in points: twelve fit the smallest window with the rest.
const ROW_HEIGHT: f32 = 16.0;

/// Diameter of a row's sign, in points: clear of those above and below it.
const ROW_SIGN: f32 = 11.0;

/// Room for a row's state, its pages and its count, in points.
const STATE_ROOM: f32 = 108.0;
const PAGES_ROOM: f32 = 64.0;
const COUNT_ROOM: f32 = 48.0;

/// Widest a row's name and its bar get, in points.
const NAME_MAX: f32 = 280.0;
const BAR_MAX: f32 = 200.0;

/// A bar narrower than this says nothing and is left out.
const BAR_MIN: f32 = 24.0;

/// Where a run stands, as its card shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    /// At work.
    Working,
    /// Stopped or failed, and not ended yet.
    Ending,
    /// Waiting for the reader to check its list.
    Check,
    /// Waiting for the reader to answer a question.
    Answer,
    /// Finished.
    Finished,
    /// Stopped by the reader.
    Stopped,
    /// Ended by an error.
    Failed,
}

impl Standing {
    /// How a run stands that ended, or did not, with `outcome`.
    fn of(progress: &ResearchProgress, outcome: Outcome, review: bool) -> Self {
        match outcome {
            Outcome::Running if review => Self::Check,
            Outcome::Running if progress.waits_for_answer() => Self::Answer,
            Outcome::Running if progress.is_ending() => Self::Ending,
            Outcome::Running => Self::Working,
            Outcome::Complete => Self::Finished,
            Outcome::Cancelled => Self::Stopped,
            Outcome::Failed => Self::Failed,
        }
    }

    /// Whether the run is still going.
    const fn is_live(self) -> bool {
        match self {
            Self::Working | Self::Ending | Self::Check | Self::Answer => true,
            Self::Finished | Self::Stopped | Self::Failed => false,
        }
    }

    /// The badge beside the run's name; a run at work has its turning marker.
    const fn badge(self) -> Option<(BadgeTone, &'static str)> {
        match self {
            Self::Working | Self::Ending => None,
            Self::Check => Some((BadgeTone::Primary, WAITING_WORD)),
            Self::Answer => Some((BadgeTone::Primary, ANSWER_WORD)),
            Self::Finished => Some((BadgeTone::Success, COMPLETE_WORD)),
            Self::Stopped => Some((BadgeTone::Secondary, STOPPED_WORD)),
            Self::Failed => Some((BadgeTone::Error, FAILED_WORD)),
        }
    }
}

/// The card's heading: the run's type and name, as in `Comparison: small-suvs`.
pub(super) fn heading(progress: &ResearchProgress) -> String {
    let kind = match progress.kind {
        ResearchKind::Report => "Report",
        ResearchKind::Compare => "Comparison",
        ResearchKind::Track => "Tracker",
    };
    format!("{kind}: {}", progress.name)
}

/// The step a run is in and what it does there.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
///
/// # Returns
///
/// `Step 4 of 7: researching 5 alternatives`, or `None` for a run that reports
/// no stages or has none open.
#[must_use]
pub fn step_line(progress: &ResearchProgress) -> Option<String> {
    let recipe = progress.recipe.as_ref()?;
    let (number, of, label) = recipe.step()?;
    let total = recipe.stages.get(number - 1).map_or(0, |stage| stage.total);
    let doing = doing(progress.kind, label, total);
    Some(format!("Step {number} of {of}: {doing}"))
}

/// What a run does in the stage `label`, which counts `total` pieces of work. A
/// stage this does not know is named by its label.
fn doing(kind: ResearchKind, label: &str, total: usize) -> String {
    let alternatives = |doing: &str, every: &str| match total {
        0 => format!("{doing} {every}"),
        _ => format!("{doing} {total} alternative{}", plural(total)),
    };
    let text = match (kind, label) {
        (_, "Your check") => "waiting for your check",
        (ResearchKind::Compare, "Understand") => "reading your request",
        (ResearchKind::Compare, "Find alternatives") => "finding alternatives",
        (ResearchKind::Compare, "Research") => {
            return alternatives("researching", "the alternatives");
        }
        (ResearchKind::Compare, "Fill gaps") => {
            return alternatives("looking for missing values of", "the alternatives");
        }
        (ResearchKind::Compare, "Score") => "scoring the alternatives",
        (ResearchKind::Track, "Prepare") => "settling what to track",
        (ResearchKind::Track, "Report pages") => "reading the pages of the report",
        (ResearchKind::Track, "Search") => "searching for items",
        (ResearchKind::Track, "Items") => "picking out the items",
        (ResearchKind::Track, "Re-check") => "re-checking items not seen this time",
        (ResearchKind::Track, "Compare") => "comparing with the last edition",
        (ResearchKind::Track, "Write") => "writing the new edition",
        (ResearchKind::Report, "Plan") => "planning the searches",
        (ResearchKind::Report, "Search") => "searching and reading",
        (ResearchKind::Report, "Analyse") => "analysing what was found",
        (ResearchKind::Report, "Check") => "checking the report",
        (ResearchKind::Report | ResearchKind::Compare, "Write") => "writing the report",
        (ResearchKind::Report | ResearchKind::Compare | ResearchKind::Track, other) => other,
    };
    text.to_string()
}

/// What a run does at this moment, and for how long it has been silent.
///
/// # Arguments
///
/// * `progress` - the run's tracker.
/// * `now` - the time it is.
///
/// # Returns
///
/// `Now: reading cars.example`; after a silence `Waiting for the model: scoring
/// Boot space (34 s)`, or how long there was nothing new when the run does not
/// wait for the model; `None` when there is nothing to say.
#[must_use]
pub fn now_line(progress: &ResearchProgress, now: Instant) -> Option<String> {
    let recipe = progress.recipe.as_ref()?;
    let doing = recipe.now.as_str();
    let Some(quiet) = recipe.quiet_for(now).map(time_text) else {
        return (!doing.is_empty()).then(|| format!("Now: {doing}"));
    };
    Some(match (recipe.waiting, doing.is_empty()) {
        (true, false) => format!("Waiting for the model: {doing} ({quiet})"),
        (true, true) => format!("Waiting for the model ({quiet})"),
        (false, false) => format!("Nothing new for {quiet}. Last: {doing}"),
        (false, true) => format!("Nothing new for {quiet}"),
    })
}

/// When the web search of a report stops, while it searches: a limit that was set
/// and not a guess.
fn web_line(progress: &ResearchProgress, now: Instant) -> Option<String> {
    let left = progress.web_search_ends()?.checked_duration_since(now)?;
    Some(format!(
        "Web search stops in {} at the latest",
        time_text(left)
    ))
}

/// `time` in whole seconds, as `34 s` or `3m 12s`.
fn time_text(time: Duration) -> String {
    let secs = time.as_secs();
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// The run's totals on one line, the zeros left out.
fn tally_line(progress: &ResearchProgress, recipe: &RecipeProgress) -> String {
    let mut parts = Vec::new();
    if progress.kind == ResearchKind::Report {
        // A report counts its pages in its other events, the ones that their
        // sites closed among those left out.
        if progress.total_sources.is_some() {
            // The first is the summary line's.
            parts.extend(counters(progress).into_iter().skip(1));
        } else {
            let closed: usize = recipe
                .tallies
                .iter()
                .filter(|(label, _)| {
                    label == tally::PAGES_REFUSED || label == tally::RULES_UNREADABLE
                })
                .map(|(_, count)| count)
                .sum();
            for (label, count) in [
                (tally::PAGES_READ, progress.fetched_count),
                (tally::PAGES_FAILED, progress.failed_count),
                ("left out", progress.excluded_live.saturating_sub(closed)),
            ] {
                parts.extend((count > 0).then(|| tally_text(label, count)));
            }
        }
    }
    let counted = recipe.tallies.iter().filter(|(_, count)| *count > 0);
    parts.extend(counted.map(|(label, count)| tally_text(label, *count)));
    parts.join(" - ")
}

/// One total in the reader's words: `1 page read`, `2 pages failed`.
fn tally_text(label: &str, count: usize) -> String {
    let (one, many) = match label {
        tally::PAGES_READ => ("page read", label),
        tally::PAGES_FAILED => ("page failed", "pages failed"),
        tally::RULES_UNREADABLE => (
            "page not read, its site's rules could not be checked",
            "pages not read, their sites' rules could not be checked",
        ),
        tally::CELLS_FILLED => ("value found", "values found"),
        "conflicts" => ("conflict", label),
        "items found" => ("item found", label),
        _ => (label, label),
    };
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What a row says, as its accessible name: `Ford Puma: done, 6 pages, 8 of 8`.
fn row_text(row: &RowView) -> String {
    let mut parts = vec![row_state(row)];
    if row.state != StageState::Failed {
        parts.extend(row_pages(row));
        parts.extend(row_count(row));
    }
    format!("{}: {}", row.label, parts.join(", "))
}

/// A row's state in words, with the reason when it failed.
fn row_state(row: &RowView) -> String {
    let word = match row.state {
        StageState::Waiting => "waiting",
        StageState::Running => "working",
        StageState::Done => "done",
        StageState::Skipped => "skipped",
        StageState::Failed => "failed",
    };
    match row.state {
        StageState::Running if !row.note.is_empty() => row.note.clone(),
        StageState::Failed if !row.note.is_empty() => format!("{word}, {}", row.note),
        StageState::Waiting
        | StageState::Running
        | StageState::Done
        | StageState::Skipped
        | StageState::Failed => word.to_string(),
    }
}

/// The pages read for a row that has started.
fn row_pages(row: &RowView) -> Option<String> {
    (row.state != StageState::Waiting).then(|| format!("{} page{}", row.pages, plural(row.pages)))
}

/// The counted work of a row that has started.
fn row_count(row: &RowView) -> Option<String> {
    (row.state != StageState::Waiting && row.total > 0)
        .then(|| format!("{} of {}", row.done, row.total))
}

/// The state of a stage or a row as the rail and the signs draw it.
const fn step_state(state: StageState) -> StepState {
    match state {
        StageState::Waiting => StepState::Pending,
        StageState::Running => StepState::Current,
        StageState::Done => StepState::Done,
        StageState::Skipped => StepState::Skipped,
        StageState::Failed => StepState::Failed,
    }
}

/// Draw the card's content above its log.
///
/// # Arguments
///
/// * `ui` - the card.
/// * `palette` - the colours.
/// * `progress` - the run's tracker.
/// * `recipe` - its stages, rows and totals.
/// * `outcome` - how the run ended, or that it has not.
/// * `review` - its list, while the run waits for it to be checked.
/// * `now` - the time it is.
///
/// # Returns
///
/// The button pressed this frame, if any.
pub(super) fn body(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    recipe: &RecipeProgress,
    outcome: Outcome,
    review: Option<&PendingReview>,
    now: Instant,
) -> Option<CardAction> {
    let standing = Standing::of(progress, outcome, review.is_some());
    let strong = rgb(palette.m3.on_surface);
    let soft = rgb(palette.m3.on_surface_variant);
    let stop = header(ui, palette, progress, standing).then_some(CardAction::Stop);
    small(ui, palette, &progress.topic, soft);
    if standing != Standing::Finished {
        rail(ui, palette, recipe, standing);
    }
    if standing.is_live() {
        // The time since the start is stated in seconds.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let elapsed = time_text(now.saturating_duration_since(progress.started_at));
        let step = match standing {
            Standing::Answer => Some(ANSWER_LINE.to_string()),
            Standing::Ending => Some(ENDING_LINE.to_string()),
            Standing::Working
            | Standing::Check
            | Standing::Finished
            | Standing::Stopped
            | Standing::Failed => step_line(progress),
        };
        two_ends(ui, palette, step.as_deref().unwrap_or("Working"), &elapsed);
    } else if let Some(text) = ending(progress, recipe, standing) {
        line(ui, palette, &text, text_size::BODY, strong, Weight::Regular);
    }
    if standing == Standing::Working && recipe.rows.is_empty() {
        stage_count(ui, palette, recipe);
    }
    let shown = |row: &&RowView| standing.is_live() || row.state == StageState::Failed;
    if standing.is_live() || standing == Standing::Finished {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for row in recipe.rows.iter().filter(shown) {
                draw_row(ui, palette, row);
            }
        });
    }
    let totals = tally_line(progress, recipe);
    if !totals.is_empty() {
        paragraph(ui, &totals, text_size::SMALL, soft);
    }
    if standing == Standing::Working {
        if let Some(text) = web_line(progress, now) {
            small(ui, palette, &text, soft);
        }
        if let Some(text) = now_line(progress, now) {
            small(ui, palette, &text, strong);
        }
    }
    // Below what changes, which has to stay in a small window with many rows.
    if standing != Standing::Finished {
        for text in skipped_lines(recipe) {
            small(ui, palette, &text, soft);
        }
    }
    for note in &recipe.notes {
        paragraph(ui, note, text_size::SMALL, soft);
    }
    let next = buttons(ui, palette, progress, recipe, standing);
    stop.or(next)
}

/// Why stages were skipped, a line for each reason: `Skipped Understand and Your
/// check: the saved list is used`. A stage without a reason has no line.
fn skipped_lines(recipe: &RecipeProgress) -> Vec<String> {
    let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
    let skipped = |stage: &&StageView| stage.state == StageState::Skipped && !stage.note.is_empty();
    for stage in recipe.stages.iter().filter(skipped) {
        match reasons.iter_mut().find(|(why, _)| *why == stage.note) {
            Some((_, labels)) => labels.push(&stage.label),
            None => reasons.push((&stage.note, vec![&stage.label])),
        }
    }
    let line = |(why, labels): (&str, Vec<&str>)| match labels.as_slice() {
        [first @ .., last] if !first.is_empty() => {
            format!("Skipped {} and {last}: {why}", first.join(", "))
        }
        labels => format!("Skipped {}: {why}", labels.concat()),
    };
    reasons.into_iter().map(line).collect()
}

/// One small line, cut at the card's edge.
fn small(ui: &mut egui::Ui, palette: &Palette, text: &str, ink: Color32) {
    line(ui, palette, text, text_size::SMALL, ink, Weight::Regular);
}

/// The card's first row: the marker, the run's type and name, its badge, its
/// depth and, while it goes on, Stop.
///
/// # Returns
///
/// Whether Stop was pressed.
fn header(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    standing: Standing,
) -> bool {
    let soft = rgb(palette.m3.on_surface_variant);
    // The row has its full height from the start, so that the marker, which is
    // placed first, is in line with the taller Stop.
    let height = if standing.is_live() {
        DENSE_SIZE
    } else {
        ui.spacing().interact_size.y
    };
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(height);
        match standing {
            Standing::Working | Standing::Ending => {
                circular_progress_slow(ui, palette, MARKER, RUNNING_LABEL);
            }
            // Nothing turns while the run waits for the reader.
            Standing::Check | Standing::Answer => sign(ui, palette, StepState::Current),
            Standing::Finished => marker(ui, palette, Outcome::Complete),
            Standing::Stopped => marker(ui, palette, Outcome::Cancelled),
            Standing::Failed => marker(ui, palette, Outcome::Failed),
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let stop = standing.is_live()
                && icon_button_dense(
                    ui,
                    palette,
                    IconButtonKind::Standard,
                    Icon::Stop,
                    STOP_LABEL,
                    None,
                )
                .clicked();
            if let Some(depth) = progress.depth() {
                let depth = match depth {
                    Depth::Shallow => "Shallow",
                    Depth::Standard => "Standard",
                    Depth::Deep => "Deep",
                };
                ui.label(RichText::new(depth).size(text_size::SMALL).color(soft));
            }
            // The name takes what is left, so that a long one is cut and moves
            // nothing off the card.
            let badge_room = standing.badge().map_or(0.0, |(_, word)| {
                crate::material::badge::badge_size(ui, word).x + space::SM
            });
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let font = label_large(ui.ctx());
                let ink = rgb(palette.m3.on_surface);
                let name = heading(progress);
                let room = ui.available_width() - badge_room;
                let galley = elided_galley(ui, &name, font, ink, room);
                let label = ui.label(galley);
                plain_tooltip(label, palette, &name);
                if let Some((tone, word)) = standing.badge() {
                    badge(ui, palette, tone, word);
                }
            });
            stop
        })
        .inner
    })
    .inner
}

/// The sign of `state` in a square of its own.
fn sign(ui: &mut egui::Ui, palette: &Palette, state: StepState) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(MARKER), Sense::hover());
    paint_sign(ui.painter(), palette, state, rect.center(), SIGN_NODE);
}

/// The rail of the run's stages.
fn rail(ui: &mut egui::Ui, palette: &Palette, recipe: &RecipeProgress, standing: Standing) {
    let steps: Vec<Step<'_>> = recipe
        .stages
        .iter()
        .map(|stage| {
            let state = match (step_state(stage.state), standing) {
                // It asked, or was stopped: nothing went wrong.
                (StepState::Failed, Standing::Answer | Standing::Ending) => StepState::Current,
                (StepState::Failed, Standing::Stopped) => StepState::Stopped,
                (state, _) => state,
            };
            // The reason of a failure has a place of its own on the card.
            let note = match state {
                StepState::Skipped => stage.note.as_str(),
                StepState::Done
                | StepState::Current
                | StepState::Pending
                | StepState::Stopped
                | StepState::Failed => "",
            };
            Step::new(&stage.label, state).with_note(note)
        })
        .collect();
    ui.add_space(space::XS);
    stage_rail(ui, palette, &steps, RAIL_LABEL);
    ui.add_space(space::XS);
}

/// `left` as the card's main line, and `right` small at its end.
fn two_ends(ui: &mut egui::Ui, palette: &Palette, left: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let soft = rgb(palette.m3.on_surface_variant);
            ui.label(RichText::new(right).size(text_size::SMALL).color(soft));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let ink = rgb(palette.m3.on_surface);
                line(ui, palette, left, text_size::BODY, ink, Weight::Regular);
            });
        });
    });
}

/// What an ended run came to: its summary, or the step it ended in.
fn ending(
    progress: &ResearchProgress,
    recipe: &RecipeProgress,
    standing: Standing,
) -> Option<String> {
    let word = match standing {
        Standing::Working | Standing::Ending | Standing::Check | Standing::Answer => return None,
        Standing::Finished => {
            let found = recipe.headline.clone().filter(|text| !text.is_empty());
            return found.or_else(|| {
                let total = progress.total_sources?;
                (progress.kind == ResearchKind::Report)
                    .then(|| format!("Report from {total} source{}", plural(total)))
            });
        }
        Standing::Stopped => STOPPED_WORD,
        Standing::Failed => FAILED_WORD,
    };
    let failed = |stage: &StageView| stage.state == StageState::Failed;
    let index = recipe.stages.iter().position(failed)?;
    let label = &recipe.stages[index].label;
    let of = recipe.stages.len();
    Some(format!("{word} at step {} of {of}: {label}", index + 1))
}

/// The counted work of the stage under way, when no row shows it.
fn stage_count(ui: &mut egui::Ui, palette: &Palette, recipe: &RecipeProgress) {
    let running = |stage: &&StageView| stage.state == StageState::Running && stage.total > 0;
    let Some(stage) = recipe.stages.iter().find(running) else {
        return;
    };
    let count = format!("{} of {}", stage.done, stage.total);
    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &count));
    let bar = (rect.width() - COUNT_ROOM - space::SM).max(0.0);
    paint_bar(
        ui,
        palette,
        rect.with_max_x(rect.left() + bar),
        stage.done,
        stage.total,
    );
    let ink = rgb(palette.m3.on_surface_variant);
    paint_text(
        ui,
        &count,
        ink,
        rect.with_min_x(rect.left() + bar + space::SM),
    );
}

/// A bar in the middle of `rect`, filled for `done` of `total`.
fn paint_bar(ui: &egui::Ui, palette: &Palette, rect: egui::Rect, done: usize, total: usize) {
    #[allow(clippy::cast_precision_loss)] // counts of pages and cells
    let share = done as f32 / total.max(1) as f32;
    let size = egui::vec2(rect.width(), TRACK_HEIGHT);
    let track = egui::Rect::from_center_size(rect.center(), size);
    paint_linear_progress(ui, palette, track, Some(share));
}

/// `text`, small, at the left of `rect` and cut at its end.
fn paint_text(ui: &egui::Ui, text: &str, ink: Color32, rect: egui::Rect) {
    let font = egui::FontId::proportional(text_size::SMALL);
    let galley = elided_galley(ui, text, font, ink, rect.width());
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(rect.left(), top), galley, ink);
}

/// Draw one row in columns: sign, name, state, pages, bar and count. A failed one
/// has its reason in place of the last four. It is one accessible node, and its
/// whole text is on hover.
fn draw_row(ui: &mut egui::Ui, palette: &Palette, row: &RowView) {
    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let text = row_text(row);
    response.widget_info(|| WidgetInfo::labeled(Role::ListItem, true, &text));
    let strong = rgb(palette.m3.on_surface);
    let soft = rgb(palette.m3.on_surface_variant);
    let mut left = rect.left();
    // The next column, `width` points wide.
    let mut column = |width: f32| {
        let end = (left + width).min(rect.right());
        let column = rect.with_min_x(left).with_max_x(end);
        left = (end + space::SM).min(rect.right());
        column
    };
    let node = column(SIGN_NODE).center();
    paint_sign(ui.painter(), palette, step_state(row.state), node, ROW_SIGN);
    let rest = space::SM.mul_add(4.0, STATE_ROOM + PAGES_ROOM + COUNT_ROOM);
    let free = (rect.width() - SIGN_NODE - space::SM - rest).max(0.0);
    let name = (free * 0.6).clamp(0.0, NAME_MAX);
    paint_text(ui, &row.label, strong, column(name));
    if row.state == StageState::Failed {
        paint_text(ui, &row_state(row), strong, column(rect.width()));
    } else {
        paint_text(ui, &row_state(row), soft, column(STATE_ROOM));
        let pages = column(PAGES_ROOM);
        if let Some(text) = row_pages(row) {
            paint_text(ui, &text, soft, pages);
        }
        let bar = column((free - name).min(BAR_MAX));
        if let Some(text) = row_count(row) {
            if bar.width() >= BAR_MIN {
                paint_bar(ui, palette, bar, row.done, row.total);
            }
            paint_text(ui, &text, soft, column(COUNT_ROOM));
        }
    }
    plain_tooltip(response, palette, &text);
}

/// The command that runs the item of a stopped run again. A `create` has made its
/// item by the time it can be stopped and is refused from then on; any other
/// command is given again as it was, because an item that was to become a tracker
/// is still a report.
fn again(progress: &ResearchProgress) -> Option<String> {
    let line = progress.invocation.as_deref()?.trim();
    Some(if line.starts_with("/research create ") {
        format!("/research update {}", progress.name)
    } else {
        line.to_string()
    })
}

/// What an ended run offers next, with the error of a failed one.
fn buttons(
    ui: &mut egui::Ui,
    palette: &Palette,
    progress: &ResearchProgress,
    recipe: &RecipeProgress,
    standing: Standing,
) -> Option<CardAction> {
    let mut offers: Vec<(&str, CardAction)> = Vec::new();
    match standing {
        Standing::Working | Standing::Ending | Standing::Check | Standing::Answer => {}
        Standing::Finished => {
            match progress.kind {
                ResearchKind::Report => {
                    offers.push((OPEN_REPORT_LABEL, CardAction::OpenReport));
                    offers.push((BUILD_DECK_LABEL, CardAction::BuildDeck));
                }
                ResearchKind::Compare => {
                    offers.push((OPEN_COMPARISON_LABEL, CardAction::OpenComparison));
                }
                ResearchKind::Track => {
                    // The first run writes the list of items and no newsletter.
                    let open = recipe.open.as_deref();
                    offers.push(if open.is_some_and(|f| f.starts_with(NEWSLETTER_PREFIX)) {
                        (OPEN_NEWSLETTER_LABEL, CardAction::OpenNewsletter)
                    } else {
                        (OPEN_REPORT_LABEL, CardAction::OpenReport)
                    });
                    offers.push((SCHEDULE_LABEL, CardAction::Schedule));
                }
            }
            offers.push((OPEN_FOLDER_LABEL, CardAction::OpenFolder));
        }
        Standing::Stopped => {
            if can_continue(progress) {
                offers.push((CONTINUE_LABEL, CardAction::Continue));
            } else if let Some(command) = again(progress) {
                let ink = rgb(palette.m3.on_surface_variant);
                let text = format!("To run it again, type {command}");
                paragraph(ui, &text, text_size::SMALL, ink);
            }
        }
        Standing::Failed => {
            let whole = failure_reason(progress).unwrap_or_else(|| FAILED_WORD.to_string());
            if can_retry(progress) {
                offers.push((RETRY_LABEL, CardAction::Retry));
            }
            if can_continue(progress) {
                offers.push((CONTINUE_LABEL, CardAction::Continue));
            }
            offers.push((COPY_ERROR_LABEL, CardAction::CopyError(whole)));
            let reason = progress.failure.as_deref().unwrap_or(FAILED_WORD);
            return error_banner(ui, palette, reason, |ui| offer(ui, palette, offers)).inner;
        }
    }
    if offers.is_empty() {
        return None;
    }
    ui.horizontal_wrapped(|ui| offer(ui, palette, offers)).inner
}

/// Draw a button for each of `offers`, and return the action of a pressed one.
fn offer(
    ui: &mut egui::Ui,
    palette: &Palette,
    offers: Vec<(&str, CardAction)>,
) -> Option<CardAction> {
    let mut pressed = None;
    for (label, action) in offers {
        if card_button(ui, palette, label) {
            pressed = Some(action);
        }
    }
    pressed
}

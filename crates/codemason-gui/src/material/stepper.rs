//! Material Design 3 stepper: a horizontal rail of steps, one node each,
//! joined by a connector and labelled beneath.
//!
//! A stepper answers "where is this run?" in one picture. It exists for work
//! that reports a sequence of states rather than a fraction - a research run's
//! phases, a deck run's stages - where a progress bar would have to invent a
//! percentage and a log would repeat what the rail says once.
//!
//! Each node carries its step's [`StepState`] in a [`Palette`] state colour:
//! `success` for a step that finished, `progress` for the one under way (a
//! filled node with a `progress_container` ring), `error` for one that failed,
//! and `outline_variant` or `muted` hollow for one still to come or skipped.
//! The connector into a finished step is drawn `success`, so a run reads as far
//! along as its last finished step. Nothing animates: the caller's own spinner
//! carries "still going", and a rail that moved would be one more thing
//! demanding attention.
//!
//! The step labels are painted, not widgets, so a rail of nine steps is one
//! accessible node ([`Role::ProgressIndicator`]) whose name
//! ([`accessible_label`]) says which step the run is on - reading nine labels
//! aloud would tell a listener less than the position does.
//!
//! [`stage_rail`] is the rail for stages that are known from the start. A sign in
//! each node says its state as well as the colour, its accessible name gives the
//! state of every stage in words ([`state_word`]), and its labels fold in a
//! narrow pane ([`RailLabels`]) where [`stepper`] cuts them.
//!
//! Dependencies: `egui`, and this crate's palette, fonts and metrics.

use egui::{Color32, Response, Role, Sense, Stroke, Vec2, WidgetInfo};

use super::{elided_galley, label_font};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Diameter of a step's node, in points.
pub const NODE: f32 = 10.0;

/// Width of the connector between two nodes, in points.
pub const CONNECTOR: f32 = 2.0;

/// Gap between a node and its label, in points.
pub const LABEL_GAP: f32 = 6.0;

/// Size of a step's label, in points: M3 Label Small.
pub const LABEL_SIZE: f32 = text_size::SMALL;

/// Width of the ring around the step under way, in points.
const CURRENT_RING: f32 = 2.0;

/// Width of a hollow node's outline, in points.
const HOLLOW_STROKE: f32 = 1.5;

/// Room left clear beside a label so two neighbours never touch, in points.
const LABEL_ROOM: f32 = space::SM;

/// A step's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepState {
    /// The step finished successfully.
    Done,
    /// The step is under way: the last one that has started and not finished.
    Current,
    /// The step has not started.
    Pending,
    /// The step was under way when the reader stopped the run.
    Stopped,
    /// The step failed.
    Failed,
    /// The step was not needed and was skipped.
    Skipped,
}

/// One node of a stepper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step<'a> {
    /// The step's name, drawn beneath its node.
    pub label: &'a str,
    /// Where the step is.
    pub state: StepState,
    /// Why it is there, for the accessible name of a [`stage_rail`], or empty.
    pub note: &'a str,
}

impl<'a> Step<'a> {
    /// A step called `label`, in `state`.
    #[must_use]
    pub const fn new(label: &'a str, state: StepState) -> Self {
        Self {
            label,
            state,
            note: "",
        }
    }

    /// This step, with `note` as why it is in its state.
    #[must_use]
    pub const fn with_note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }
}

/// The colour of a step's node.
///
/// # Arguments
///
/// * `state` - where the step is.
/// * `palette` - the colours.
///
/// # Returns
///
/// The role the node is filled or stroked with: `success` when finished,
/// `progress` while under way, `error` when failed, the M3 `secondary` when
/// stopped, `muted` when skipped, and `outline_variant` while still to come.
#[must_use]
pub fn node_colour(state: StepState, palette: &Palette) -> Color32 {
    match state {
        StepState::Done => palette.success,
        StepState::Current => palette.progress,
        StepState::Failed => palette.error,
        StepState::Skipped => palette.muted,
        StepState::Stopped => rgb(palette.m3.secondary),
        StepState::Pending => rgb(palette.m3.outline_variant),
    }
}

/// The colour of a step's label.
///
/// A label is text, so it is drawn in a text role rather than the node's
/// state colour: state colours do not reach the 4.5:1 floor as small text on
/// every theme, and a rail of nine coloured words is the clutter the rail
/// exists to remove. Only a step still to come is dimmed further.
///
/// # Arguments
///
/// * `state` - where the step is.
/// * `palette` - the colours.
///
/// # Returns
///
/// `on_surface` for a step that has been reached, `muted` for one that has
/// not.
#[must_use]
pub fn label_colour(state: StepState, palette: &Palette) -> Color32 {
    match state {
        StepState::Done | StepState::Current | StepState::Stopped | StepState::Failed => {
            rgb(palette.m3.on_surface)
        }
        StepState::Pending | StepState::Skipped => palette.muted,
    }
}

/// The accessible name of a rail: `label` and where the run is on it.
///
/// # Arguments
///
/// * `steps` - the rail's steps.
/// * `label` - what the rail is, e.g. `Research phases`.
///
/// # Returns
///
/// `<label>: step <n> of <m> - <name>` for the step under way, else for the
/// first failed or stopped one when none is under way, else `<label>: <k> of <m> done`
/// when every step reached is finished, and `<label>: nothing to show` for an
/// empty rail.
#[must_use]
pub fn accessible_label(steps: &[Step<'_>], label: &str) -> String {
    let total = steps.len();
    if total == 0 {
        return format!("{label}: nothing to show");
    }
    // The step under way wins over a failed one: a run can fail a phase and
    // carry on (a gather phase that loses sources still synthesises), so a rail
    // reading `[Done, Failed, Current]` is on its current step, not its failed
    // one. Searching for both in one pass would announce whichever came first.
    let position = steps
        .iter()
        .position(|step| step.state == StepState::Current)
        .or_else(|| {
            steps
                .iter()
                .position(|step| matches!(step.state, StepState::Failed | StepState::Stopped))
        });
    match position {
        Some(index) => format!(
            "{label}: step {} of {total} - {}",
            index + 1,
            steps[index].label
        ),
        None => {
            let done = steps
                .iter()
                .filter(|step| step.state == StepState::Done)
                .count();
            format!("{label}: {done} of {total} done")
        }
    }
}

/// Draw a stepper: one node per step, joined by a connector, each labelled
/// beneath its node.
///
/// The rail fills the ui's available width and is as tall as a node plus its
/// label. Labels are spread evenly and cut with an ellipsis to their column, so
/// a narrow pane shortens the names rather than overlapping them.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the rail fills its available width.
/// * `palette` - the colours.
/// * `steps` - the steps, left to right; an empty rail draws nothing.
/// * `label` - what the rail is, for its accessible name (see
///   [`accessible_label`]).
///
/// # Returns
///
/// The rail's response, hoverable but not clickable.
pub fn stepper(ui: &mut egui::Ui, palette: &Palette, steps: &[Step<'_>], label: &str) -> Response {
    let font = label_font(ui.ctx(), LABEL_SIZE);
    let label_height = ui.ctx().fonts_mut(|fonts| fonts.row_height(&font));
    let height = NODE + LABEL_GAP + label_height;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let name = accessible_label(steps, label);
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &name));
    if steps.is_empty() || !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect);
    let column = rect.width() / steps.len() as f32;
    let centre_y = rect.top() + NODE / 2.0;
    let mut previous: Option<f32> = None;
    for (index, step) in steps.iter().enumerate() {
        let x = column.mul_add(index as f32 + 0.5, rect.left());
        if let Some(from) = previous {
            // The connector is only "travelled" when the step it leads into
            // has finished; a failed or skipped step leaves the rail unfilled
            // past it, so the eye stops where the run did.
            let colour = match step.state {
                StepState::Done => palette.success,
                _ => rgb(palette.m3.outline_variant),
            };
            painter.line_segment(
                [egui::pos2(from, centre_y), egui::pos2(x, centre_y)],
                Stroke::new(CONNECTOR, colour),
            );
        }
        draw_node(&painter, palette, step.state, egui::pos2(x, centre_y));
        let ink = label_colour(step.state, palette);
        let text = elided_galley(ui, step.label, font.clone(), ink, column - LABEL_ROOM);
        let room = (rect.right() - text.size().x).max(rect.left());
        let pos = egui::pos2(
            (x - text.size().x / 2.0).clamp(rect.left(), room),
            centre_y + NODE / 2.0 + LABEL_GAP,
        );
        painter.galley(pos, text, ink);
        previous = Some(x);
    }
    response
}

/// Draw one node at `centre`: filled, or hollow while a step is still to
/// come or was skipped.
fn draw_node(painter: &egui::Painter, palette: &Palette, state: StepState, centre: egui::Pos2) {
    let colour = node_colour(state, palette);
    let radius = NODE / 2.0;
    match state {
        StepState::Pending | StepState::Skipped | StepState::Stopped => {
            painter.circle_stroke(centre, radius, Stroke::new(HOLLOW_STROKE, colour));
        }
        StepState::Current => {
            painter.circle_filled(
                centre,
                radius + CURRENT_RING + 1.0,
                palette.progress_container,
            );
            painter.circle_filled(centre, radius, colour);
        }
        StepState::Done | StepState::Failed => {
            painter.circle_filled(centre, radius, colour);
        }
    }
}

/// The height of a rail: a node, the gap and one label line.
///
/// # Arguments
///
/// * `ctx` - the window's context, for its fonts.
///
/// # Returns
///
/// The height [`stepper`] allocates, in points.
#[must_use]
pub fn height(ctx: &egui::Context) -> f32 {
    let font = label_font(ctx, LABEL_SIZE);
    let label_height = ctx.fonts_mut(|fonts| fonts.row_height(&font));
    NODE + LABEL_GAP + label_height
}

/// Diameter of a [`stage_rail`]'s node, in points: room for a sign.
pub const SIGN_NODE: f32 = 14.0;

/// Width of the lines of a sign, in points.
const SIGN_STROKE: f32 = 1.8;

/// The word for a step's state, for a row's text and an accessible name.
#[must_use]
pub const fn state_word(state: StepState) -> &'static str {
    match state {
        StepState::Done => "done",
        StepState::Current => "under way",
        StepState::Pending => "to come",
        StepState::Stopped => "stopped",
        StepState::Failed => "failed",
        StepState::Skipped => "skipped",
    }
}

/// How the labels of a [`stage_rail`] fit under its nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailLabels {
    /// Each on one line.
    OneLine,
    /// Each on up to two lines, broken between words.
    TwoLines,
    /// Only the one of the stage under way, or of the one that failed or was
    /// stopped.
    CurrentOnly,
}

/// How the labels of `steps` fit on a [`stage_rail`] of `width` points.
#[must_use]
pub fn rail_labels(ui: &egui::Ui, steps: &[Step<'_>], width: f32) -> RailLabels {
    #[allow(clippy::cast_precision_loss)] // a handful of steps
    let room = width / steps.len().max(1) as f32 - LABEL_ROOM;
    let font = label_font(ui.ctx(), LABEL_SIZE);
    let ink = Color32::PLACEHOLDER; // theme-literal-ok: measured and never drawn
    let wide = |text: &str| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_string(), font.clone(), ink);
        galley.size().x
    };
    // The words of a label that go on its first line, and the rest.
    let fits_on_two = |label: &str| {
        let breaks = label.match_indices(' ').map(|(at, _)| label.split_at(at));
        wide(label) <= room
            || breaks
                .into_iter()
                .any(|(first, rest)| wide(first) <= room && wide(rest.trim_start()) <= room)
    };
    if steps.iter().all(|step| wide(step.label) <= room) {
        RailLabels::OneLine
    } else if steps.iter().all(|step| fits_on_two(step.label)) {
        RailLabels::TwoLines
    } else {
        RailLabels::CurrentOnly
    }
}

/// Draw the stages of a run: a node per stage, joined by a connector, with a
/// sign in it for its state and its label beneath.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the rail fills its available width.
/// * `palette` - the colours.
/// * `steps` - the stages, left to right; no stages draw nothing.
/// * `label` - what the rail is, for its accessible name.
///
/// # Returns
///
/// The rail's response, hoverable but not clickable. Its accessible name is
/// that of [`accessible_label`] with the state of every stage after it.
pub fn stage_rail(
    ui: &mut egui::Ui,
    palette: &Palette,
    steps: &[Step<'_>],
    label: &str,
) -> Response {
    let font = label_font(ui.ctx(), LABEL_SIZE);
    let line = ui.ctx().fonts_mut(|fonts| fonts.row_height(&font));
    let width = ui.available_width();
    let labels = rail_labels(ui, steps, width);
    let lines = if labels == RailLabels::TwoLines {
        2.0
    } else {
        1.0
    };
    let height = line.mul_add(lines, SIGN_NODE + LABEL_GAP);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let states: Vec<String> = steps
        .iter()
        .map(|step| {
            let state = format!("{} {}", step.label, state_word(step.state));
            if step.note.is_empty() {
                state
            } else {
                format!("{state} ({})", step.note)
            }
        })
        .collect();
    let name = format!("{}. {}", accessible_label(steps, label), states.join(", "));
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &name));
    if steps.is_empty() || !ui.is_rect_visible(rect) {
        return response;
    }
    // The soft edge of a ring reaches past the node.
    let painter = ui.painter_at(rect.expand(1.0));
    #[allow(clippy::cast_precision_loss)] // a handful of steps
    let column = width / steps.len() as f32;
    let centre_y = rect.top() + SIGN_NODE / 2.0;
    let mut previous: Option<f32> = None;
    for (index, step) in steps.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)] // a handful of steps
        let x = column.mul_add(index as f32 + 0.5, rect.left());
        let clear = SIGN_NODE / 2.0 + 3.0;
        if let Some(from) = previous {
            let colour = match step.state {
                StepState::Done | StepState::Skipped | StepState::Current => palette.success,
                StepState::Failed | StepState::Pending | StepState::Stopped => {
                    rgb(palette.m3.outline_variant)
                }
            };
            painter.line_segment(
                [
                    egui::pos2(from + clear, centre_y),
                    egui::pos2(x - clear, centre_y),
                ],
                Stroke::new(CONNECTOR, colour),
            );
        }
        paint_sign(
            &painter,
            palette,
            step.state,
            egui::pos2(x, centre_y),
            SIGN_NODE,
        );
        previous = Some(x);
        let shown = matches!(
            step.state,
            StepState::Current | StepState::Stopped | StepState::Failed
        );
        if labels == RailLabels::CurrentOnly && !shown {
            continue;
        }
        let room = match labels {
            RailLabels::CurrentOnly => width,
            RailLabels::OneLine | RailLabels::TwoLines => column - LABEL_ROOM,
        };
        let ink = label_colour(step.state, palette);
        let mut job =
            egui::text::LayoutJob::simple(step.label.to_string(), font.clone(), ink, room);
        job.halign = egui::Align::Center;
        let text = painter.layout_job(job);
        let half = text.size().x / 2.0;
        let middle = x.clamp(
            rect.left() + half,
            (rect.right() - half).max(rect.left() + half),
        );
        painter.galley(
            egui::pos2(middle, rect.top() + SIGN_NODE + LABEL_GAP),
            text,
            ink,
        );
    }
    response
}

/// Paint a step's node with the sign of its state at `centre`: a check, a cross,
/// a dash for a skipped one, a dot in a ring for the one under way, a square in a
/// ring for one that was stopped, and an empty circle for one to come.
///
/// # Arguments
///
/// * `painter` - where to paint.
/// * `palette` - the colours.
/// * `state` - where the step is.
/// * `centre` - the middle of the node.
/// * `size` - its diameter; a rail's is [`SIGN_NODE`].
pub fn paint_sign(
    painter: &egui::Painter,
    palette: &Palette,
    state: StepState,
    centre: egui::Pos2,
    size: f32,
) {
    let radius = size / 2.0;
    let scale = size / SIGN_NODE;
    let colour = node_colour(state, palette);
    let sign = Stroke::new(SIGN_STROKE * scale, rgb(palette.m3.surface));
    let at = |x: f32, y: f32| centre + Vec2::new(x, y) * scale;
    match state {
        StepState::Done => {
            painter.circle_filled(centre, radius, colour);
            painter.line(vec![at(-3.2, 0.2), at(-1.0, 2.4), at(3.2, -2.2)], sign);
        }
        StepState::Failed => {
            painter.circle_filled(centre, radius, colour);
            painter.line_segment([at(-2.4, -2.4), at(2.4, 2.4)], sign);
            painter.line_segment([at(-2.4, 2.4), at(2.4, -2.4)], sign);
        }
        StepState::Current => {
            painter.circle_stroke(centre, radius - 1.0, Stroke::new(2.0, colour));
            painter.circle_filled(centre, 3.0 * scale, colour);
        }
        StepState::Skipped => {
            let ring = Stroke::new(HOLLOW_STROKE, colour);
            painter.circle_stroke(centre, radius - 1.0, ring);
            painter.line_segment([at(-2.6, 0.0), at(2.6, 0.0)], ring);
        }
        StepState::Stopped => {
            let ring = Stroke::new(HOLLOW_STROKE, colour);
            painter.circle_stroke(centre, radius - 1.0, ring);
            let square = egui::Rect::from_center_size(centre, Vec2::splat(4.6 * scale));
            painter.rect_filled(square, 0.0, colour);
        }
        StepState::Pending => {
            let ring = Stroke::new(HOLLOW_STROKE, rgb(palette.m3.outline));
            painter.circle_stroke(centre, radius - 1.0, ring);
        }
    }
}

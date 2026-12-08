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
//! Dependencies: `egui`, and this crate's palette, fonts and metrics.

use egui::{Color32, CornerRadius, Response, Role, Sense, Stroke, Vec2, WidgetInfo};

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
}

impl<'a> Step<'a> {
    /// A step called `label`, in `state`.
    #[must_use]
    pub const fn new(label: &'a str, state: StepState) -> Self {
        Self { label, state }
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
/// `progress` while under way, `error` when failed, `muted` when skipped, and
/// the M3 `outline_variant` while still to come.
#[must_use]
pub fn node_colour(state: StepState, palette: &Palette) -> Color32 {
    match state {
        StepState::Done => palette.success,
        StepState::Current => palette.progress,
        StepState::Failed => palette.error,
        StepState::Skipped => palette.muted,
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
        StepState::Done | StepState::Current | StepState::Failed => rgb(palette.m3.on_surface),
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
/// first failed one when none is under way, else `<label>: <k> of <m> done`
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
                .position(|step| step.state == StepState::Failed)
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
        StepState::Pending | StepState::Skipped => {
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

/// Paint the rail's nodes into `rect` without adding a widget, for a caller
/// that lays its own row out and whose accessible name already says where the
/// run is.
///
/// Nodes are spread evenly across `rect` and no labels are drawn, so a caller
/// using this draws its own.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `palette` - the colours.
/// * `states` - the steps' states, left to right.
/// * `rect` - the band the rail occupies; its height is the node diameter.
pub fn paint_stepper(ui: &egui::Ui, palette: &Palette, states: &[StepState], rect: egui::Rect) {
    if states.is_empty() || !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    let column = rect.width() / states.len() as f32;
    let centre_y = rect.center().y;
    let mut previous: Option<f32> = None;
    for (index, state) in states.iter().enumerate() {
        let x = column.mul_add(index as f32 + 0.5, rect.left());
        if let Some(from) = previous {
            let colour = match state {
                StepState::Done => palette.success,
                _ => rgb(palette.m3.outline_variant),
            };
            painter.line_segment(
                [egui::pos2(from, centre_y), egui::pos2(x, centre_y)],
                Stroke::new(CONNECTOR, colour),
            );
            previous = Some(x);
        } else {
            previous = Some(x);
        }
        draw_node(&painter, palette, *state, egui::pos2(x, centre_y));
    }
}

/// Corner radius of a node, for a caller that draws its own marker instead of
/// a circle.
#[must_use]
pub fn node_radius() -> CornerRadius {
    CornerRadius::same((NODE / 2.0) as u8)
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

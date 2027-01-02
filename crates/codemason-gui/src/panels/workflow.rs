//! The `Run` side of the Workflow tab ([`super::workflow_tab`]): one workflow
//! run, live.
//!
//! From top to bottom, below the tab's own header: the run picker with the run's
//! status and what can be done with the run, the graph (`workflow_canvas`), the
//! list of steps, and the details of the selected step with the decision an
//! approval waits for. The list shows what the graph shows and is the way to a
//! step by keyboard: it is one Tab stop, and the arrow keys move its selection.
//!
//! Everything drawn is what `App::refresh_workflow_pane` keeps in
//! `App::workflow_pane`; a frame reads no storage and arranges no steps.
//! Clicks are collected while the pane is drawn and acted on afterwards.
//!
//! Only a person decides about a step: `App::request_workflow_action` is called
//! here for a click or key press on one of the pane's buttons, and by the
//! question that [`CANCEL_RUN`] opens. [`SHOW_APPROVAL`] only goes to a step that
//! waits. The pane starts no run and writes no workflow file.
//!
//! Names, messages and output come from a workflow file, a model or a command.
//! They are drawn literally: no Markdown, no links, no images.
//!
//! Dependencies: `egui`, `codemason-app-core` for the run, and
//! [`crate::material`].

pub mod form;
mod items;

use codemason_agent::workflow::DisplayStatus;
use codemason_agent::workflow::render::{cost_text, short_run_id};
use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::{
    Exit, FormDrafts, ItemKey, ItemText, RunView, StepState, StepView, WorkflowPane,
    WorkflowPaneAction, shown_text,
};
use codemason_storage::{TreeCost, WorkflowStepRow};
use egui::{
    EventFilter, FontId, Id, Key, Modifiers, Response, Role, ScrollArea, Sense, Vec2, ViewportId,
    WidgetInfo,
};

use super::keyboard_owner;
use super::workflow_canvas::{self, Canvas, CanvasEvent, canvas};
use super::workflow_tab::keyboard::{self, Home, pane_id, takes_keyboard};
use super::workflow_tab::{header, no_active_workflow};
use crate::dialogs::{is_multiple_click, workflow_cancel};
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, HEIGHT, button};
use crate::material::feedback::{card_divider, error_banner};
use crate::material::select::select;
use crate::material::step_card::{ROW_HEIGHT, StepCard, StepTone, step_row};
use crate::material::strip::{Weight, line, paragraph};
use crate::material::text_field::outlined_text_area;
use crate::material::{one_line, paint_focus_ring};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::panel_windows::pass_nr;
use crate::workflow_slot::workflow_slot;
use crate::written_out::written_out;

/// The name under which the graph keeps its view.
const CANVAS: &str = "run";

/// The button that shows the whole graph.
pub const FIT: &str = "Fit";

/// The button that approves the selected step.
pub const APPROVE: &str = "Approve";

/// The button that rejects the selected step.
pub const REJECT: &str = "Reject";

/// The button that asks whether to cancel the run.
pub const CANCEL_RUN: &str = "Cancel run";

/// The button that continues an interrupted run.
pub const RESUME: &str = "Resume";

/// What a resume does to a Team step, shown where Resume is.
pub const TEAM_RESUME: &str =
    "A resume starts the team again: the team begins again, with new teammates and tasks.";

/// The button that shows the session of the selected step.
pub const OPEN_SESSION: &str = "Open session";

/// The button that goes to the next step that waits for a decision. It only
/// selects the step: it never decides.
pub const SHOW_APPROVAL: &str = "Show";

/// Accessible name of the list of steps.
pub const STEPS_LABEL: &str = "Workflow steps";

/// Label of the run picker.
pub const RUN_LABEL: &str = "Workflow run";

/// Label of the note that goes with a decision.
pub const NOTE_LABEL: &str = "Note (optional)";

/// Shown until the first read of a run has landed.
pub const READING: &str = "Reading the run...";

/// Shown over a run that could not be read again.
pub const STALE: &str = "The run could not be read again. What is shown can be out of date.";

/// Shown when the shown run could be read, but not the list of runs.
pub const LIST_STALE: &str = "The list of runs could not be read again.";

/// Shown at an approval of an interrupted run, whose decision has no effect
/// until the run goes on.
pub const DECISION_NEEDS_RESUME: &str =
    "The run is interrupted. A decision is kept, but the run goes on only after Resume.";

/// Shown at the note of an approval that someone else has decided meanwhile.
pub const ALREADY_DECIDED: &str = "This step is already decided. The note is not used.";

/// The same when the approval ended without a decision.
const NO_LONGER_WAITS: &str = "This step no longer waits for a decision. The note is not used.";

/// The most rows of the step list on screen at once.
const LIST_ROWS: usize = 6;

/// The share of the pane's height that the graph gets.
const GRAPH_SHARE: f32 = 0.3;

/// The most height of the graph for its width: a graph is wide, so in a narrow
/// pane more height would stay empty.
const GRAPH_ASPECT: f32 = 0.6;

/// The least height of the graph.
const GRAPH_MIN_HEIGHT: f32 = 140.0;

/// The most height of one text in the details; a longer one scrolls.
const TEXT_HEIGHT: f32 = 220.0;

/// The most characters of a run's name in the picker, and of an error.
const NAME_CHARS: usize = 40;
const ERROR_CHARS: usize = 600;

/// What a person asked for in one frame, done after the pane is drawn.
enum Request {
    /// Select this item of the selected step.
    SelectItem(ItemKey),
    SelectRun(String),
    SelectStep(String),
    /// Select this step, which waits for a decision, and bring that into view.
    ShowApproval(String),
    Act(WorkflowPaneAction),
    /// Ask whether to cancel the run with this id.
    AskCancel(String),
    OpenSession(String),
}

/// The approval whose details scroll into view when they are drawn next.
#[derive(Debug, Clone, Default)]
struct Reveal {
    run: String,
    step: String,
    /// The pass in which it was asked for. It counts only in the next one, which can
    /// belong to the same frame.
    pass: u64,
}

/// The egui memory slot of the [`Reveal`]. Each window has one of its own, as it
/// has its own count of passes.
fn reveal_slot(window: ViewportId) -> Id {
    Id::unique(("codemason_workflow_reveal", window))
}

/// The egui memory slot of the rectangle that [`SHOW_APPROVAL`] had when the pointer
/// pressed it, for as long as the pointer stays in it. It is a place in one window.
fn pressed_show_slot(window: ViewportId) -> Id {
    Id::unique(("codemason_workflow_pressed_show", window))
}

/// Forget what the pane has noted for `window`, which is closed for good.
pub(super) fn forget_window(ctx: &egui::Context, window: ViewportId) {
    ctx.data_mut(|d| {
        d.remove::<Reveal>(reveal_slot(window));
        d.remove::<egui::Rect>(pressed_show_slot(window));
    });
}

/// Forget what the noted workflow has left in egui's memory, as it is closed.
pub(super) fn forget(ctx: &egui::Context) {
    workflow_canvas::forget(ctx, CANVAS);
    StepList::forget(ctx, list_id(ctx));
    let picker = picker_slot(ctx);
    ctx.data_mut(|d| d.remove::<Id>(picker));
}

/// Whether the pointer was in `rect` in all of `events`. A pointer that is gone has
/// not been elsewhere: a finger is gone after each tap.
fn stays_in(rect: egui::Rect, events: &[egui::Event]) -> bool {
    events.iter().all(|event| match event {
        egui::Event::PointerMoved(at) | egui::Event::PointerButton { pos: at, .. } => {
            rect.contains(*at)
        }
        _ => true,
    })
}

/// Remember that a click of the pointer pressed [`SHOW_APPROVAL`], which is at `rect`,
/// in this frame.
fn note_pressed_show(ctx: &egui::Context, mut rect: egui::Rect) {
    let events = ctx.input(|i| i.events.clone());
    let released = events.iter().enumerate().rev().find_map(|(index, event)| {
        let egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            ..
        } = event
        else {
            return None;
        };
        Some((index, *pos))
    });
    if let Some((index, at)) = released {
        // egui also takes a click just beside a button.
        rect.extend_with(at);
        if stays_in(rect, &events[index..]) {
            let slot = pressed_show_slot(ctx.viewport_id());
            ctx.data_mut(|d| d.insert_temp(slot, rect));
        }
    }
}

/// Forget that the pointer pressed [`SHOW_APPROVAL`] once it has left the place where
/// that was.
///
/// Until then a click does not approve or reject: the scroll after the press can
/// have brought that button under the pointer, and the person can mean `Show`. Call
/// it in every frame of the window that shows the pane, before the pane is drawn,
/// also when it is hidden.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn follow_pointer(ctx: &egui::Context) {
    let slot = pressed_show_slot(ctx.viewport_id());
    let Some(rect) = ctx.data(|d| d.get_temp::<egui::Rect>(slot)) else {
        return;
    };
    let has_left = ctx.input(|i| !stays_in(rect, &i.events));
    if has_left {
        ctx.data_mut(|d| d.remove::<egui::Rect>(slot));
    }
}

/// The place of the pane in the window, as if nothing was scrolled.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// The height of the whole pane, so that a message that comes and goes does
    /// not resize the graph.
    height: f32,
    /// Where its contents begin, and where the middle of the tab is.
    top: f32,
    middle: f32,
}

/// Draw the `Run` side of the Workflow tab, filling `ui`, and do what was asked for in it.
///
/// # Arguments
///
/// * `ui` - the pane's ui.
/// * `app` - the App whose `workflow_pane` is shown.
/// * `palette` - the colours.
pub fn workflow_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let pane = &app.workflow_pane;
    let is_reading = pane.run.is_none()
        && pane.is_reading()
        && (pane.selected_run.is_some() || !pane.has_looked());
    if is_reading {
        // Nothing else may have the keyboard yet, and it must not go to the prompt.
        let whole = ui.interact(ui.max_rect(), pane_id(), Sense::click());
        takes_keyboard(ui, &whole);
    }
    let middle = ui.max_rect().center().y;
    let run = pane.run.as_ref().map(|run| &run.report.run);
    let title = run.map_or_else(String::new, |run| one_line(&run.name));
    let header = header(ui, app, palette, &title);
    let blocked = app.workflow_actions_blocked();
    let pane = &mut app.workflow_pane;
    let mut request = None;
    let place = Place {
        height: ui.available_height(),
        top: ui.cursor().top() + space::SM,
        middle,
    };
    ScrollArea::vertical()
        .id_salt("workflow_pane")
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(space::SM as i8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
                    let drafts = &mut app.workflow_forms;
                    pane_body(
                        ui,
                        pane,
                        drafts,
                        palette,
                        place,
                        is_reading,
                        blocked,
                        &mut request,
                    );
                });
        });
    let picker = picker_slot(ui.ctx());
    let picker = ui.data(|d| d.get_temp::<Id>(picker));
    let drawn = |id| keyboard_owner::registered_now(ui.ctx(), id);
    let first = [Some(list_id(ui.ctx())), picker]
        .into_iter()
        .flatten()
        .find(|id| drawn(*id));
    let nothing = if is_reading {
        pane_id()
    } else {
        header.segment
    };
    let home = Home {
        control: first.unwrap_or(nothing),
        is_ready: !is_reading,
    };
    keyboard::keep(ui, app, home);

    if let Some(pressed) = header.pressed {
        pressed.perform(ui.ctx(), app);
    }
    let Some(request) = request else {
        return;
    };
    match request {
        Request::SelectRun(id) => app.select_workflow_run(id),
        Request::SelectStep(id) => app.workflow_pane.select_step(Some(id)),
        Request::SelectItem(item) => app.workflow_pane.select_item(Some(item)),
        Request::ShowApproval(step) => {
            if let Some(run) = &app.workflow_pane.run {
                let reveal = Reveal {
                    run: run.report.run.id.clone(),
                    step: step.clone(),
                    pass: pass_nr(ui.ctx()),
                };
                let slot = reveal_slot(ui.ctx().viewport_id());
                ui.data_mut(|d| d.insert_temp(slot, reveal));
            }
            app.workflow_pane.select_step(Some(step));
        }
        Request::Act(action) => app.request_workflow_action(action),
        Request::AskCancel(id) => workflow_cancel::open(ui.ctx(), &id),
        Request::OpenSession(id) => app.open_workflow_step_session(&id),
    }
    // What was asked for changes parts of the window that are already drawn.
    ui.ctx().request_repaint();
}

/// The pane from top to bottom, below the header.
#[allow(clippy::too_many_arguments)]
fn pane_body(
    ui: &mut egui::Ui,
    pane: &mut WorkflowPane,
    drafts: &mut FormDrafts,
    palette: &Palette,
    place: Place,
    is_reading: bool,
    blocked: bool,
    request: &mut Option<Request>,
) {
    // Taken in any case, so that it never scrolls to something drawn later.
    let slot = reveal_slot(ui.ctx().viewport_id());
    let reveal = ui.data_mut(|d| d.remove_temp::<Reveal>(slot));
    if !pane.runs.is_empty() || pane.run.is_some() {
        run_picker(ui, pane, palette, request);
    }
    if let Some(error) = &pane.error {
        let what = if pane.run.is_some() {
            STALE
        } else {
            "The run could not be read."
        };
        error_line(ui, palette, what, error);
    } else if let Some(error) = &pane.list_error {
        error_line(ui, palette, LIST_STALE, error);
    }
    if let Some(error) = &pane.action_error {
        error_line(ui, palette, "The last action failed.", error);
    }

    let Some(run) = &pane.run else {
        if is_reading {
            paragraph(
                ui,
                READING,
                text_size::BODY,
                rgb(palette.m3.on_surface_variant),
            );
        } else if pane.error.is_none() {
            no_active_workflow(ui, palette, place.top, place.middle);
        }
        return;
    };

    let fit = run_actions(ui, palette, run, blocked, request);
    run_notes(ui, palette, run);
    match &run.graph {
        Ok(graph) => {
            let width = ui.available_width();
            let share = (place.height * GRAPH_SHARE).min(width * GRAPH_ASPECT);
            let size = Vec2::new(width, share.max(GRAPH_MIN_HEIGHT));
            let selected = pane.selected_step();
            let cards = run.steps.iter().map(|step| {
                let id = step.id.as_str();
                (id, card_of(step, selected == Some(id)))
            });
            let shown = Canvas {
                slot: CANVAS,
                shown: &run.report.run.id,
                graph,
                cards: cards.collect(),
                selected,
                selected_link: None,
                fit,
                reveal: false,
                keeps_arrows: false,
                exits: None,
            };
            let event = ui
                .allocate_ui(size, |ui| {
                    ui.set_min_size(size);
                    canvas(ui, palette, &shown)
                })
                .inner;
            match event {
                Some(CanvasEvent::Select(step)) => *request = Some(Request::SelectStep(step)),
                // A view-only canvas reports nothing else.
                Some(
                    CanvasEvent::SelectLink(_)
                    | CanvasEvent::SelectNothing
                    | CanvasEvent::Move { .. }
                    | CanvasEvent::Connect { .. },
                )
                | None => {}
            }
        }
        Err(reason) => plain_text(
            ui,
            palette,
            "graph_error",
            "The stored workflow file cannot be drawn",
            reason,
            false,
        ),
    }
    let selected = pane.selected_step().map(str::to_string);
    let selected = selected.as_deref();
    step_list(ui, palette, run, selected, request);
    if let Some(step) = run.steps.iter().find(|s| Some(s.id.as_str()) == selected) {
        let chosen = Chosen {
            run,
            step,
            item: pane.selected_item().cloned(),
            output: pane.item_output(),
        };
        let typed = (&mut pane.note, drafts);
        let asked = details(ui, palette, &chosen, typed, blocked, request);
        let pass = pass_nr(ui.ctx());
        if reveal.is_some_and(|it| {
            it.run == run.report.run.id && it.step == step.id && it.pass + 1 == pass
        }) {
            bring_into_view(ui, asked);
        }
    }
}

/// Scroll the pane to `rect`, or to its top if it is higher than the visible part.
fn bring_into_view(ui: &egui::Ui, rect: egui::Rect) {
    let needed = rect.expand(ui.spacing().item_spacing.y).height();
    let is_higher = needed > ui.clip_rect().height();
    ui.scroll_to_rect(rect, is_higher.then_some(egui::Align::TOP));
}

/// An error under `what`, in the pane's banner.
fn error_line(ui: &mut egui::Ui, palette: &Palette, what: &str, error: &str) {
    let error: String = error.chars().take(ERROR_CHARS).collect();
    error_banner(ui, palette, &format!("{what}\n{error}"), |_| ());
}

/// A button of the pane.
fn pane_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ButtonKind,
    icon: Option<Icon>,
    label: &str,
) -> Response {
    let response = button(ui, palette, kind, icon, label);
    takes_keyboard(ui, &response);
    response
}

/// The egui memory slot of the run picker's id.
fn picker_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_run_picker_field"))
}

/// The choice of the run to show.
fn run_picker(
    ui: &mut egui::Ui,
    pane: &WorkflowPane,
    palette: &Palette,
    request: &mut Option<Request>,
) {
    let label = |id: &str, name: &str, status: DisplayStatus| {
        let name: String = one_line(name).chars().take(NAME_CHARS).collect();
        format!("{name} {}, {}", short_run_id(id), status.as_str())
    };
    let mut runs: Vec<(&str, String)> = pane
        .runs
        .iter()
        .map(|run| (run.id.as_str(), label(&run.id, &run.name, run.status)))
        .collect();
    // An older run can be opened by its id.
    if let Some(shown) = &pane.run {
        let run = &shown.report.run;
        if !runs.iter().any(|(id, _)| *id == run.id) {
            runs.push((&run.id, label(&run.id, &run.name, shown.report.status)));
        }
    }
    let current = pane.selected_run.as_deref();
    let mut chosen = runs
        .iter()
        .position(|(id, _)| Some(*id) == current)
        // No option: the field stays empty.
        .unwrap_or(runs.len());
    let labels: Vec<&str> = runs.iter().map(|(_, label)| label.as_str()).collect();
    // The label sits on the field's top edge.
    ui.add_space(space::XS);
    let id = workflow_slot(ui.ctx(), Id::unique("codemason_workflow_run_picker"));
    let response = select(ui, palette, id, RUN_LABEL, &labels, &mut chosen);
    let slot = picker_slot(ui.ctx());
    ui.data_mut(|d| d.insert_temp(slot, response.id));
    takes_keyboard(ui, &response);
    if response.changed()
        && let Some((id, _)) = runs.get(chosen)
    {
        *request = Some(Request::SelectRun((*id).to_string()));
    }
}

/// The icon of a run's status.
const fn status_icon(status: DisplayStatus) -> Icon {
    match status {
        DisplayStatus::Running => Icon::Autofix,
        DisplayStatus::Waiting => Icon::Warning,
        DisplayStatus::Interrupted => Icon::Stop,
        DisplayStatus::Completed => Icon::Check,
        DisplayStatus::Failed => Icon::Cross,
        DisplayStatus::Cancelled => Icon::Minimize,
    }
}

/// What the run has cost, why it ended, and where it works when a job started it or it can only be
/// looked at. The folder of a job's run is shown for every one: a person who approves
/// it from another project must see whose rules hold.
fn run_notes(ui: &mut egui::Ui, palette: &Palette, run: &RunView) {
    if run.report.cost != TreeCost::default() {
        let text = format!("Cost: {}", cost_text(&run.report.cost));
        let ink = rgb(palette.m3.on_surface_variant);
        paragraph(ui, &text, text_size::BODY, ink);
    }
    if let Some(reason) = &run.report.run.reason {
        plain_text(ui, palette, "run_reason", "Reason", reason, false);
    }
    let is_viewed = !run.own_folder;
    if !run.report.run.from_job && !is_viewed {
        return;
    }
    let font = FontId::proportional(text_size::BODY);
    // On one line: a name must not add a line that looks like one of the app.
    let folder = written_out(ui.ctx(), &font, &run.report.run.working_dir).replace('\n', "\\u{a}");
    let supporting = rgb(palette.m3.on_surface_variant);
    if run.report.run.from_job {
        let text =
            format!("A job started this run. It works in {folder}, by the rules of that folder.");
        paragraph(ui, &text, text_size::BODY, supporting);
    }
    if is_viewed {
        let text = format!("This run belongs to {folder}. It can only be viewed here.");
        paragraph(ui, &text, text_size::BODY, supporting);
    }
}

/// `text` in bold after `icon`.
fn icon_line(ui: &mut egui::Ui, palette: &Palette, icon: Icon, text: &str) {
    let colour = rgb(palette.m3.on_surface);
    ui.horizontal(|ui| {
        ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
        line(ui, palette, text, text_size::BODY, colour, Weight::Strong);
    });
}

/// How the run stands and the buttons that are about the whole run. Returns
/// whether Fit was pressed.
fn run_actions(
    ui: &mut egui::Ui,
    palette: &Palette,
    run: &RunView,
    blocked: bool,
    request: &mut Option<Request>,
) -> bool {
    let resume = run.allows(&WorkflowPaneAction::Resume);
    let cancel = run.allows(&WorkflowPaneAction::Cancel);
    // A press belongs to the run that is drawn, never to one drawn later.
    let fit = ui
        .push_id(&run.report.run.id, |ui| {
            ui.horizontal_wrapped(|ui| {
                // The status sits at the middle of the buttons beside it.
                ui.set_row_height(HEIGHT);
                let status = run.report.status;
                let text = format!("Status: {}", status.as_str());
                icon_line(ui, palette, status_icon(status), &text);
                let fit = run.graph.is_ok()
                    && pane_button(ui, palette, ButtonKind::Outlined, None, FIT).clicked();
                if blocked {
                    ui.disable();
                }
                if resume && pane_button(ui, palette, ButtonKind::Tonal, None, RESUME).clicked() {
                    *request = Some(Request::Act(WorkflowPaneAction::Resume));
                }
                if cancel
                    && pane_button(ui, palette, ButtonKind::Outlined, None, CANCEL_RUN).clicked()
                {
                    *request = Some(Request::AskCancel(run.report.run.id.clone()));
                }
                fit
            })
            .inner
        })
        .inner;
    // A resume starts a team again, with new teammates and tasks: say so where Resume is.
    let has_team = run.steps.iter().any(|step| step.kind == Some("team"));
    if resume && has_team {
        let colour = rgb(palette.m3.on_surface_variant);
        paragraph(ui, TEAM_RESUME, text_size::BODY, colour);
    }
    fit
}

/// The icon and colours of a step's state.
pub(super) const fn look(state: StepState) -> (Icon, StepTone) {
    match state {
        StepState::NotStarted => (Icon::Maximize, StepTone::Idle),
        StepState::Running => (Icon::Autofix, StepTone::Active),
        StepState::Waiting => (Icon::Warning, StepTone::Attention),
        StepState::Interrupted => (Icon::Stop, StepTone::Muted),
        StepState::Cancelled => (Icon::Minimize, StepTone::Muted),
        StepState::Finished(
            Exit::Done | Exit::Confirmed | Exit::Approved | Exit::Answered | Exit::Yes | Exit::No,
        ) => (Icon::Check, StepTone::Good),
        StepState::Finished(
            Exit::Failed | Exit::Contradicted | Exit::Rejected | Exit::Declined,
        ) => (Icon::Cross, StepTone::Bad),
        StepState::Finished(Exit::Uncertain) => (Icon::Info, StepTone::Bad),
    }
}

/// The name of a step's type.
fn kind_of(step: &StepView) -> &'static str {
    step.kind.unwrap_or("step")
}

/// `step` as the graph and the list show it. One with items has their count in place
/// of its type, and a condition what it compares.
fn card_of(step: &StepView, selected: bool) -> StepCard<'_> {
    let (icon, tone) = look(step.state);
    StepCard {
        title: &step.id,
        kind: (step.progress.as_deref())
            .or(step.comparison.as_deref())
            .unwrap_or_else(|| kind_of(step)),
        state: step.state.as_str(),
        icon,
        tone,
        selected,
    }
}

/// The id of the step list, which takes the keyboard for all its rows.
fn list_id(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_steps"))
}

/// The first step that waits for a decision after the row `at`, going round to
/// the start of the list.
fn next_waiting(run: &RunView, at: Option<usize>) -> Option<&StepView> {
    let (before, after) = run.steps.split_at(at.map_or(0, |at| at + 1));
    let mut steps = after.iter().chain(before);
    steps.find(|step| step.state == StepState::Waiting)
}

/// What of `run` waits for a person: its approvals, its forms, or both. `None` when
/// nothing does.
fn waiting_text(run: &RunView) -> Option<String> {
    let waiting = run.steps.iter().filter(|s| s.state == StepState::Waiting);
    let (forms, approvals): (Vec<&StepView>, Vec<&StepView>) =
        waiting.partition(|step| !step.fields.is_empty());
    let own = run.own_folder;
    let part = |count: usize, what: &str, who: &str| {
        let who = if own { "you" } else { who };
        match count {
            0 => None,
            1 => Some(format!("1 {what} waits for {who}")),
            _ => Some(format!("{count} {what}s wait for {who}")),
        }
    };
    let parts = [
        part(approvals.len(), "approval", "a decision"),
        part(forms.len(), "form", "answers"),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Every step as a row, under a line that says how many approvals wait and has
/// the button to the next of them.
fn step_list(
    ui: &mut egui::Ui,
    palette: &Palette,
    run: &RunView,
    selected: Option<&str>,
    request: &mut Option<Request>,
) {
    let at = run
        .steps
        .iter()
        .position(|s| Some(s.id.as_str()) == selected);
    if let Some(text) = waiting_text(run) {
        // The button keeps the focus when a message comes or goes above it.
        ui.push_id("waiting", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(HEIGHT);
                icon_line(ui, palette, Icon::Warning, &text);
                let show = pane_button(ui, palette, ButtonKind::Text, None, SHOW_APPROVAL);
                if show.clicked()
                    && let Some(step) = next_waiting(run, at)
                {
                    // Also after a click, so that a key goes on from here.
                    show.request_focus();
                    if show.clicked_by(egui::PointerButton::Primary) {
                        note_pressed_show(ui.ctx(), show.rect.intersect(ui.clip_rect()));
                    }
                    *request = Some(Request::ShowApproval(step.id.clone()));
                }
            });
        });
    }
    if run.steps.is_empty() {
        return;
    }

    let rows = run.steps.iter().enumerate();
    let list = StepList {
        id: list_id(ui.ctx()),
        label: STEPS_LABEL,
        shown: &run.report.run.id,
        rows: rows
            .map(|(index, step)| card_of(step, at == Some(index)))
            .collect(),
        at,
        first_is_apart: false,
        only_in_view: false,
        height: ROW_HEIGHT * run.steps.len().min(LIST_ROWS) as f32,
    };
    let (response, to) = list.show(ui, palette);
    takes_keyboard(ui, &response);
    if let Some(to) = to {
        *request = Some(Request::SelectStep(run.steps[to].id.clone()));
    }
}

/// The height of the line under a first row that is set apart, with its margins.
pub(super) const APART_HEIGHT: f32 = space::XS + 1.0 + space::XS;

/// A list box of steps: one Tab stop, in which the arrow keys move the
/// selection. The workflow editor draws its list with it as well.
pub(super) struct StepList<'a> {
    /// The egui id of the list, which takes the keyboard for all its rows.
    pub id: Id,
    /// Its accessible name.
    pub label: &'a str,
    /// What it is a list of: a run id or a file path.
    pub shown: &'a str,
    pub rows: Vec<StepCard<'a>>,
    /// The selected row.
    pub at: Option<usize>,
    /// Whether the first row is no step: a line sets it apart from the steps.
    pub first_is_apart: bool,
    /// Whether rows that are scrolled away are left out, for a list that can be long.
    pub only_in_view: bool,
    /// Its height in points; more rows scroll.
    pub height: f32,
}

impl StepList<'_> {
    /// The egui memory slot of the row of the list `id` that was scrolled to last.
    fn in_view_slot(id: Id) -> Id {
        id.with("in_view")
    }

    /// Forget the list `id`, whose workflow is closed.
    pub(super) fn forget(ctx: &egui::Context, id: Id) {
        ctx.data_mut(|d| d.remove::<Option<(String, String)>>(Self::in_view_slot(id)));
    }

    /// Draw the list over the available width.
    ///
    /// Returns its response and the row that the person selected. The caller
    /// registers the list with [`keyboard_owner`].
    pub(super) fn show(&self, ui: &mut egui::Ui, palette: &Palette) -> (Response, Option<usize>) {
        let size = Vec2::new(ui.available_width(), self.height);
        let (_, rect) = ui.allocate_space(size);
        let list = ui.interact(rect, self.id, Sense::click());
        list.widget_info(|| WidgetInfo::labeled(Role::ListBox, ui.is_enabled(), self.label));
        let mut to = list_key(ui, &list, self.at, self.rows.len());

        // The row of a newly selected step scrolls into view, once, so that a
        // person can still scroll away from it.
        let slot = Self::in_view_slot(self.id);
        let title = self
            .at
            .and_then(|at| self.rows.get(at))
            .map(|row| row.title);
        let current = title.map(|title| (self.shown.to_string(), title.to_string()));
        let moved =
            ui.data(|d| d.get_temp::<Option<(String, String)>>(slot)) != Some(current.clone());
        let mut rows = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        ScrollArea::vertical()
            .id_salt(self.id.with("rows"))
            .auto_shrink(false)
            .show(&mut rows, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
                for (index, card) in self.rows.iter().enumerate() {
                    let place = egui::Rect::from_min_size(ui.cursor().min, size);
                    if self.only_in_view && !ui.is_rect_visible(place) {
                        let (_, rect) = ui.allocate_space(size);
                        if moved && self.at == Some(index) {
                            ui.scroll_to_rect(rect, None);
                        }
                        continue;
                    }
                    let row = ui.push_id(index, |ui| step_row(ui, palette, card)).inner;
                    if self.first_is_apart && index == 0 {
                        ui.add_space(space::XS);
                        card_divider(ui, palette);
                        ui.add_space(space::XS);
                    }
                    if row.clicked() {
                        list.request_focus();
                        to = Some(index);
                    }
                    if moved && self.at == Some(index) {
                        row.scroll_to_me(None);
                    }
                }
            });
        ui.data_mut(|d| d.insert_temp(slot, current));
        paint_focus_ring(ui, &list, egui::CornerRadius::same(radius::XS), palette);
        (list, to)
    }
}

/// The row that a key press moves the selection to, while the list has the
/// focus. `at` is the selected row.
fn list_key(ui: &egui::Ui, list: &Response, at: Option<usize>, rows: usize) -> Option<usize> {
    if !list.has_focus() {
        return None;
    }
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            list.id,
            EventFilter {
                vertical_arrows: true,
                ..EventFilter::default()
            },
        );
    });
    let last = rows.saturating_sub(1);
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let to = if pressed(Key::ArrowDown) {
        at.map_or(0, |at| (at + 1).min(last))
    } else if pressed(Key::ArrowUp) {
        at.map_or(last, |at| at.saturating_sub(1))
    } else if pressed(Key::Home) {
        0
    } else if pressed(Key::End) {
        last
    } else {
        return None;
    };
    (Some(to) != at).then_some(to)
}

/// The selected step and what of it is selected.
struct Chosen<'a> {
    run: &'a RunView,
    step: &'a StepView,
    /// The selected item.
    item: Option<ItemKey>,
    /// See [`WorkflowPane::item_output`].
    output: ItemText,
}

/// Everything about the selected step. Returns the part from its name down to the
/// decision or the form. `typed` is the note of a decision and what is typed in forms.
fn details(
    ui: &mut egui::Ui,
    palette: &Palette,
    chosen: &Chosen<'_>,
    (note, drafts): (&mut String, &mut FormDrafts),
    blocked: bool,
    request: &mut Option<Request>,
) -> egui::Rect {
    let m3 = &palette.m3;
    let (run, step) = (chosen.run, chosen.step);
    let typing = ui.scope_id().with(("typing", &run.report.run.id, &step.id));
    // The state of the details (what is open or scrolled) and their buttons
    // belong to one attempt: a press never lands on a step drawn later.
    ui.push_id((&run.report.run.id, &step.id, step.attempts.len()), |ui| {
        ui.separator();
        let mut asked = ui.cursor();
        paragraph(ui, &step.id, text_size::LARGE, rgb(m3.on_surface));
        let mut about = format!("{}, {}", kind_of(step), step.state.as_str());
        if step.attempts.len() > 1 {
            about = format!("{about}, attempt {}", step.attempts.len());
        }
        paragraph(ui, &about, text_size::BODY, rgb(m3.on_surface_variant));
        if let Some(comparison) = &step.comparison {
            paragraph(ui, comparison, text_size::BODY, rgb(m3.on_surface));
        }

        let latest = step.attempts.last();
        session_button(ui, palette, latest, OPEN_SESSION, request);
        if step.fields.is_empty() {
            decision(ui, palette, run, step, note, blocked, request);
        } else {
            form::form(ui, palette, run, step, (drafts, typing), blocked, request);
        }
        *asked.bottom_mut() = ui.min_rect().bottom();
        if let Some(attempt) = latest {
            items::items(ui, palette, chosen, attempt, request);
            attempt_texts(ui, palette, step, attempt);
        }
        let earlier = step.attempts.len().saturating_sub(1);
        for attempt in step.attempts[..earlier].iter().rev() {
            ui.push_id(attempt.attempt, |ui| {
                earlier_attempt(ui, palette, chosen, attempt, request);
            });
        }
        asked
    })
    .inner
}

/// Whether `button`, which decides or sends something, was pressed on purpose.
fn is_meant(ui: &egui::Ui, button: &Response) -> bool {
    if !button.clicked() || is_multiple_click(ui.ctx()) {
        // The first click was for what was here before, such as `Show`, which scrolls
        // these buttons under the pointer.
        return false;
    }
    let slot = pressed_show_slot(ui.ctx().viewport_id());
    let is_at_show = ui.data(|d| d.get_temp::<egui::Rect>(slot)).is_some();
    // A key decides wherever the pointer is.
    !(is_at_show && button.clicked_by(egui::PointerButton::Primary))
}

/// The question of an approval and, while it waits, the note and the buttons
/// that answer it.
fn decision(
    ui: &mut egui::Ui,
    palette: &Palette,
    run: &RunView,
    step: &StepView,
    note: &mut String,
    blocked: bool,
    request: &mut Option<Request>,
) {
    if let Some(waiting) = run.report.waiting.iter().find(|w| w.step == step.id) {
        plain_text(ui, palette, "message", "Question", &waiting.message, false);
    }
    let answered = matches!(
        step.state,
        StepState::Finished(Exit::Approved | Exit::Rejected)
    );
    // A step that waits has an attempt.
    let attempt = step.attempts.last().map_or(0, |latest| latest.attempt);
    let approve = WorkflowPaneAction::Approve {
        step: step.id.clone(),
        attempt,
        note: String::new(),
    };
    let waits = run.allows(&approve);
    let resumable = run.allows(&WorkflowPaneAction::Resume);
    if resumable && (waits || answered) {
        paragraph(
            ui,
            DECISION_NEEDS_RESUME,
            text_size::BODY,
            rgb(palette.m3.on_surface),
        );
    }
    let id = ui.scope_id().with("note");
    if !waits {
        late_note(ui, palette, id, note, answered);
        return;
    }
    ui.add_space(space::XS);
    let field = outlined_text_area(ui, palette, id, NOTE_LABEL, note, 56.0, None, false);
    takes_keyboard(ui, &field);
    ui.horizontal_wrapped(|ui| {
        if blocked {
            ui.disable();
        }
        let approve = pane_button(ui, palette, ButtonKind::Filled, None, APPROVE);
        let reject = pane_button(ui, palette, ButtonKind::Outlined, None, REJECT);
        let (step, text) = (step.id.clone(), note.clone());
        let action = if is_meant(ui, &approve) {
            WorkflowPaneAction::Approve {
                step,
                attempt,
                note: text,
            }
        } else if is_meant(ui, &reject) {
            WorkflowPaneAction::Reject {
                step,
                attempt,
                note: text,
            }
        } else {
            return;
        };
        *request = Some(Request::Act(action));
    });
}

/// The note field `id` of an approval that waits no more, for as long as it
/// keeps the keyboard.
///
/// Someone who types a note while another person decides would type on into the
/// prompt if the field went away. What is typed here is dropped when they leave.
fn late_note(ui: &mut egui::Ui, palette: &Palette, id: Id, note: &mut String, answered: bool) {
    let slot = id.with("late");
    if !ui.memory(|m| m.has_focus(id)) {
        if ui.data_mut(|d| d.remove_temp::<bool>(slot)).is_some() {
            note.clear();
        }
        return;
    }
    ui.data_mut(|d| d.insert_temp(slot, true));
    let why = if answered {
        ALREADY_DECIDED
    } else {
        NO_LONGER_WAITS
    };
    paragraph(ui, why, text_size::BODY, rgb(palette.m3.on_surface));
    ui.add_space(space::XS);
    let field = outlined_text_area(ui, palette, id, NOTE_LABEL, note, 56.0, None, false);
    takes_keyboard(ui, &field);
}

/// An attempt before the latest: a button that opens and closes what it left.
fn earlier_attempt(
    ui: &mut egui::Ui,
    palette: &Palette,
    chosen: &Chosen<'_>,
    attempt: &WorkflowStepRow,
    request: &mut Option<Request>,
) {
    let slot = ui.scope_id().with("open");
    let open = ui.data(|d| d.get_temp(slot).unwrap_or(false));
    let ended = attempt
        .exit
        .as_deref()
        .unwrap_or_else(|| attempt.status.as_str());
    let label = format!("Attempt {}: {ended}", attempt.attempt);
    let icon = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let response = pane_button(ui, palette, ButtonKind::Text, Some(icon), &label);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_expanded(open);
    });
    if response.clicked() {
        ui.data_mut(|d| d.insert_temp(slot, !open));
        ui.ctx().request_repaint();
    }
    if open {
        let label = format!("{OPEN_SESSION} of attempt {}", attempt.attempt);
        session_button(ui, palette, Some(attempt), &label, request);
        items::items(ui, palette, chosen, attempt, request);
        attempt_texts(ui, palette, chosen.step, attempt);
    }
}

/// The button to the session of `attempt`, when it has one.
fn session_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    attempt: Option<&WorkflowStepRow>,
    label: &str,
    request: &mut Option<Request>,
) {
    if let Some(session) = attempt.and_then(|attempt| attempt.session_id.as_ref())
        && pane_button(ui, palette, ButtonKind::Tonal, None, label).clicked()
    {
        *request = Some(Request::OpenSession(session.clone()));
    }
}

/// What an attempt left: its output, or the note of a decision, and its reason.
fn attempt_texts(ui: &mut egui::Ui, palette: &Palette, step: &StepView, attempt: &WorkflowStepRow) {
    let has_session = attempt.session_id.is_some();
    if let Some(reason) = attempt.reason.as_deref().filter(|text| !text.is_empty()) {
        plain_text(ui, palette, "reason", "Reason", reason, has_session);
    }
    if !step.fields.is_empty() {
        form::answers(ui, palette, &step.fields, attempt);
        return;
    }
    if let Some(output) = attempt.output.as_deref().filter(|text| !text.is_empty()) {
        let decided = matches!(
            step.state,
            StepState::Finished(Exit::Approved | Exit::Rejected)
        );
        let heading = if decided { "Note" } else { "Output" };
        plain_text(ui, palette, "output", heading, output, has_session);
    }
}

/// `text` exactly as it is, under `heading`, in a scroll area of its own.
/// `has_session` says whether a session holds what is cut off.
fn plain_text(
    ui: &mut egui::Ui,
    palette: &Palette,
    salt: &str,
    heading: &str,
    text: &str,
    has_session: bool,
) {
    let m3 = &palette.m3;
    let supporting = rgb(m3.on_surface_variant);
    let (shown, cut) = shown_text(text);
    paragraph(ui, heading, text_size::SMALL, supporting);
    ScrollArea::vertical()
        .id_salt(salt)
        .max_height(TEXT_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            paragraph(ui, shown, text_size::BODY, rgb(m3.on_surface));
        });
    if cut {
        let rest = if has_session {
            "Only the first 32 KB are shown. The session has the rest."
        } else {
            "Only the first 32 KB are shown."
        };
        paragraph(ui, rest, text_size::SMALL, supporting);
    }
}

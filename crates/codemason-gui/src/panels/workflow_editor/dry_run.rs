//! The dry run of the open workflow, which is drawn in place of the editor: the
//! path so far, the graph, and what the selected step would do with a button for
//! each of its results.
//!
//! Nothing is started here. A press on a result only tells the
//! [`DryRunView`] how the step ends, and that works out what a real run would do
//! next. Only a person's press does that.
//!
//! In a wide pane the parts are side by side; else they are stacked and scroll.
//! What the dry run is, its buttons and the count of agent starts stay in sight.
//! The results are above the prompt, so that a long one never hides them. It has a box
//! of its own, which the keyboard scrolls.
//!
//! Names, prompts and messages come from a file and are drawn literally, with
//! hidden characters written out.
//!
//! Dependencies: `egui`, `codemason-app-core` for the dry run, and
//! [`crate::material`].

use codemason_app_core::app::App;
use codemason_app_core::workflow_dry_run::{DryEnd, DryRun, DryRunView, DryStep, Shown};
use codemason_app_core::workflow_editor::{Document, Input, Step};
use codemason_app_core::workflow_pane::{Exit, StepState};
use egui::{
    CornerRadius, Event, EventFilter, FocusDirection, FontId, Id, Key, Modifiers, Rect, Response,
    Role, ScrollArea, Sense, Vec2, WidgetInfo,
};

use super::super::workflow::{StepList, look};
use super::super::workflow_canvas::{Canvas, CanvasEvent, canvas};
use super::super::workflow_tab::keyboard::{is_covered, takes_keyboard};
use super::keyboard::list_id;
use super::settings::{COMMAND, MESSAGE, PROMPT};
use super::{
    Command, FIT, GRAPH_ASPECT, GRAPH_HEIGHT, LIST_ROWS, LIST_WIDTH, MIN_HEIGHT, SETTINGS_WIDTH,
    View, WIDE, count, icon_line, pane_button, severity_icon,
};
use crate::dialogs::is_multiple_click;
use crate::dialogs::workflow_editor::{literal, what_it_does};
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, HEIGHT};
use crate::material::feedback::notice;
use crate::material::paint_focus_ring;
use crate::material::step_card::{ROW_HEIGHT, StepCard, StepTone};
use crate::material::strip::{Weight, paragraph};
use crate::material::text_field::{fits_in_field, outlined_text_area, outlined_text_field_with_id};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::panel_windows::frame_nr;
use crate::workflow_slot::workflow_slot;
use crate::written_out::written_out;

/// The name under which the graph keeps its view, apart from that of the editor.
pub(super) const CANVAS: &str = "dry run";

/// Says what the pane shows.
pub const DRY_RUN_TITLE: &str = "DRY RUN - nothing is started";

/// The button that takes the last result back.
pub const BACK: &str = "Back";

/// The button that goes to the beginning.
pub const RESTART: &str = "Restart";

/// The button that goes back to the editor.
pub const CLOSE_DRY_RUN: &str = "Close dry run";

/// Heading and accessible name of the list of results and open steps.
pub const PATH_LABEL: &str = "Path so far";

/// Before how many agents a real run would have started.
pub const AGENT_STARTS: &str = "Agent starts";

/// Heading of the fields for the inputs.
pub const INPUTS: &str = "Inputs";

/// Heading of the results of a step.
pub const RESULT: &str = "Result";

/// The state of a step that waits for a free place.
pub const QUEUED: &str = "queued";

/// Shown at an end that is good.
pub const WOULD_COMPLETE: &str = "The run would complete";

/// Shown at an end that is not.
pub const WOULD_FAIL: &str = "The run would fail";

/// Said of a check by an agent, whose prompt does not hold all that it is told.
const VERDICT: &str = "The agent is also told how to give its verdict.";

/// The most height of a prompt, command or message; a longer one scrolls.
const TEXT_HEIGHT: f32 = 240.0;

/// How far an arrow key scrolls such a text.
const SCROLL_LINE: f32 = 20.0;

/// How much of what is in sight of it Page Up and Page Down scroll.
const SCROLL_PAGE: f32 = 0.8;

/// The height of a field for an input with several lines.
const AREA_HEIGHT: f32 = 96.0;

/// The least width of the pane at which the title has room for the count of agent
/// starts beside it.
const TITLE_ROW: f32 = 440.0;

/// The most of the height in sight that the path takes in a narrow pane, so that the
/// results below it are in sight too.
const PATH_SHARE: f32 = 0.25;

/// Draw the open dry run, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the rest of the pane.
/// * `app` - the App whose dry run is shown.
/// * `document` - the open workflow.
/// * `view` - its dry run.
/// * `palette` - the colours.
/// * `commands` - gets what the person asks for.
pub(super) fn dry_run_ui(
    ui: &mut egui::Ui,
    app: &App,
    document: &Document,
    view: &DryRunView,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    let margin = egui::Margin::same(space::SM as i8);
    let mut pane = Pane {
        document,
        view,
        palette,
        is_covered: is_covered(ui.ctx(), app),
        is_step_entered: false,
        commands,
    };
    let is_enabled = !app.workflow_editor_blocked();
    ui.add_enabled_ui(is_enabled, |ui| {
        // What is scrolled or focused belongs to one file.
        ui.push_id(("dry run", &document.file().path), |ui| {
            let above = egui::Margin {
                bottom: 0,
                ..margin
            };
            egui::Frame::new().inner_margin(above).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
                pane.header(ui);
            });
            ScrollArea::vertical()
                .id_salt("workflow_dry_run")
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
                        pane.regions(ui);
                    });
                });
        });
    });
}

/// A step as the path or the graph shows it, with what its card borrows.
struct Row {
    title: String,
    kind: &'static str,
    state: DryStep,
}

impl Row {
    fn card(&self, selected: bool) -> StepCard<'_> {
        let (state, icon, tone) = standing(self.state);
        StepCard {
            title: &self.title,
            kind: self.kind,
            state,
            icon,
            tone,
            selected,
        }
    }
}

/// Where a step stands, in words, and the icon and colours of that. They are those
/// of a run ([`look`]).
const fn standing(state: DryStep) -> (&'static str, Icon, StepTone) {
    let (text, shown_as) = match state {
        DryStep::Running => ("now", StepState::Running),
        DryStep::Waiting => ("waiting", StepState::Waiting),
        DryStep::Queued => (QUEUED, StepState::NotStarted),
        DryStep::Finished(exit) => (exit.as_str(), StepState::Finished(exit)),
        DryStep::Skipped => ("skipped", StepState::Cancelled),
        DryStep::NotReached => ("not reached", StepState::NotStarted),
    };
    let (icon, tone) = look(shown_as);
    (text, icon, tone)
}

/// `text` from the file, as the body text of the pane shows it.
fn plain(ui: &egui::Ui, text: &str) -> String {
    written_out(ui.ctx(), &FontId::proportional(text_size::BODY), text)
}

/// Whether Enter or Space presses a button in this frame, and not the mouse: with
/// `true` if it only repeats, because a person holds it.
fn key_press(ctx: &egui::Context) -> Option<bool> {
    ctx.input(|i| {
        let presses = i.events.iter().filter_map(|event| match event {
            Event::Key {
                key: Key::Enter | Key::Space,
                pressed: true,
                repeat,
                ..
            } => Some(*repeat),
            _ => None,
        });
        // One press of its own is enough.
        presses
            .reduce(|all, repeat| all && repeat)
            .filter(|_| !i.pointer.primary_clicked())
    })
}

/// The keys without modifiers that were pressed in this frame, in their order.
fn plain_keys(ui: &egui::Ui) -> Vec<Key> {
    ui.input(|i| {
        let keys = i.events.iter().filter_map(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } => Some(*key),
            _ => None,
        });
        keys.collect()
    })
}

/// Keep egui from moving the focus off `control`, which has it, at an arrow key.
fn keep_arrows(ui: &egui::Ui, control: Id) {
    let filter = EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(control, filter);
        // The filter counts only from the second frame with the focus on. A Tab has
        // moved the focus by now, so only an arrow can be left.
        m.move_focus(FocusDirection::None);
    });
}

/// Move the keyboard along `buttons` with the plain arrow keys, and never off them:
/// egui would take it to any control of the window.
fn follow_arrows(ui: &egui::Ui, buttons: &[Response]) {
    let Some(at) = buttons.iter().position(Response::has_focus) else {
        return;
    };
    let last = buttons.len() - 1;
    let mut to = at;
    for key in plain_keys(ui) {
        match key {
            Key::ArrowLeft | Key::ArrowUp => to = to.saturating_sub(1),
            Key::ArrowRight | Key::ArrowDown => to = (to + 1).min(last),
            _ => {}
        }
    }
    let button = &buttons[to];
    button.request_focus();
    keep_arrows(ui, button.id);
    if to != at {
        // The row can wrap.
        ui.scroll_to_rect(button.rect.expand(space::SM), None);
        ui.ctx().request_repaint();
    }
}

/// The dry run while it is drawn.
struct Pane<'a> {
    document: &'a Document,
    view: &'a DryRunView,
    palette: &'a Palette,
    /// Whether something in front of the pane takes the keys.
    is_covered: bool,
    /// Whether the focus has come to a control of the selected step in this frame.
    is_step_entered: bool,
    commands: &'a mut Vec<Command>,
}

impl Pane<'_> {
    /// What this is, how many agents were started, and the buttons.
    fn header(&mut self, ui: &mut egui::Ui) {
        let (palette, run) = (self.palette, self.view.run());
        let most = self.view.workflow().limits.agent_starts;
        let starts = format!("{AGENT_STARTS}: {} of {most}", run.agent_starts());
        let mut facts = vec![(Icon::Agent, starts)];
        // Only warnings are left: a workflow with errors has no dry run.
        let warnings = count(self.document.issues().iter());
        facts.extend(warnings.map(|(severity, text)| (severity_icon(severity), text)));
        // Few rows, so that the results are high up in a low pane.
        let width = ui.available_width();
        let fitting = if width < WIDE {
            usize::from(width >= TITLE_ROW)
        } else {
            facts.len()
        };
        let (beside, below) = facts.split_at(fitting);
        ui.horizontal(|ui| {
            notice(ui, palette, Icon::Info, DRY_RUN_TITLE);
            for (icon, text) in beside {
                // Farther apart than an icon and its text.
                ui.add_space(space::SM);
                icon_line(ui, palette, *icon, text, Weight::Regular);
            }
        });
        for (icon, text) in below {
            icon_line(ui, palette, *icon, text, Weight::Regular);
        }
        let has_choices = !run.choices().is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(HEIGHT);
            for (kind, label, enabled, command) in [
                (ButtonKind::Tonal, BACK, has_choices, Command::Back),
                (ButtonKind::Text, RESTART, has_choices, Command::Restart),
                (ButtonKind::Text, FIT, true, Command::Fit),
                (
                    ButtonKind::Outlined,
                    CLOSE_DRY_RUN,
                    true,
                    Command::CloseDryRun,
                ),
            ] {
                if pane_button(ui, palette, kind, None, label, enabled).clicked() {
                    self.commands.push(command);
                }
            }
        });
    }

    /// The path, what is selected, and the graph. Tab goes through them in this
    /// order, as in the editor.
    fn regions(&mut self, ui: &mut egui::Ui) {
        if ui.available_width() < WIDE {
            // Not by the path: the results below must not move as that grows.
            let fitting = (ui.clip_rect().height() * PATH_SHARE / ROW_HEIGHT) as usize;
            let steps = self.view.workflow().steps.len();
            let rows = steps.min(LIST_ROWS).min(fitting).max(1);
            self.heading(ui, PATH_LABEL);
            self.path(ui, ROW_HEIGHT * rows as f32);
            // For the focus ring of the list.
            ui.add_space(space::XS);
            self.selected(ui);
            let width = ui.available_width();
            let size = Vec2::new(width, GRAPH_HEIGHT.clamp(width * GRAPH_ASPECT));
            let (_, place) = ui.allocate_space(size);
            self.graph(ui, place);
            return;
        }
        let bottom = ui.clip_rect().bottom() - space::SM;
        let height = (bottom - ui.cursor().top()).max(MIN_HEIGHT);
        // The step scrolls by itself, so it is no higher than what is in sight of a low
        // pane: then all of it can be in sight at once.
        let in_sight = ui.clip_rect().shrink(space::SM).height();
        let step_height = height.min(in_sight.max(ROW_HEIGHT));
        let column = egui::Layout::top_down(egui::Align::Min);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(LIST_WIDTH, height), column, |ui| {
                ui.set_width(LIST_WIDTH);
                let top = ui.cursor().top();
                self.heading(ui, PATH_LABEL);
                let left = height - (ui.cursor().top() - top);
                self.path(ui, left.max(ROW_HEIGHT));
            });
            let width = ui.available_width() - SETTINGS_WIDTH - space::SM;
            let (_, place) = ui.allocate_space(Vec2::new(width, height));
            let size = Vec2::new(SETTINGS_WIDTH, step_height);
            let step = ui.allocate_ui_with_layout(size, column, |ui| {
                ui.set_width(SETTINGS_WIDTH);
                ScrollArea::vertical()
                    // Each selection begins at its top.
                    .id_salt(self.selection_id())
                    .auto_shrink(false)
                    .max_height(step_height)
                    .show(ui, |ui| {
                        // For the bar, and the focus ring at the edge.
                        ui.set_max_width(ui.available_width() - space::SM);
                        self.selected(ui);
                    });
            });
            // Not at a press of the mouse, which is on something in sight. The text would
            // move under the pointer, and egui takes that for a selection by dragging. A
            // quick press is over within its frame.
            let is_pressed = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
            if self.is_step_entered && !is_pressed {
                // The area of the step brings the control into view only within itself.
                ui.scroll_to_rect(step.response.rect, None);
            }
            self.graph(ui, place);
        });
    }

    /// Differs for all that can be selected, also when a step is there again: a
    /// press never lands on what is drawn later.
    fn selection_id(&self) -> Id {
        let at = match self.view.shown() {
            Some(Shown::Choice(index)) => Some(*index),
            Some(Shown::Step(_)) | None => None,
        };
        let choices = self.view.run().choices().len();
        Id::unique((self.view.shown_step(), at, choices))
    }

    /// The type of a step.
    fn kind(&self, id: &str) -> &'static str {
        let step = self.view.workflow().steps.get(id);
        step.map_or("step", Step::kind)
    }

    /// Every result that was chosen, and then the open steps, in a list of this
    /// `height`.
    fn path(&mut self, ui: &mut egui::Ui, height: f32) {
        let path = self.view.path();
        let run = self.view.run();
        let rows: Vec<Row> = path
            .iter()
            .enumerate()
            .filter_map(|(at, shown)| {
                let (id, state) = match shown {
                    Shown::Choice(index) => {
                        let choice = run.choices().get(*index)?;
                        (&choice.step, DryStep::Finished(choice.exit))
                    }
                    Shown::Step(id) => (id, run.step(id)),
                };
                Some(Row {
                    // The number tells the rounds of a loop apart.
                    title: format!("{} {}", at + 1, plain(ui, id)),
                    kind: self.kind(id),
                    state,
                })
            })
            .collect();
        let at = path.iter().position(|row| Some(row) == self.view.shown());
        let file = self.document.file().path.display().to_string();
        let list = StepList {
            // That of the editor's list, which it stands in for: the keyboard
            // comes back to it when a button is gone.
            id: list_id(ui.ctx()),
            label: PATH_LABEL,
            shown: &file,
            rows: rows
                .iter()
                .enumerate()
                .map(|(row, it)| it.card(at == Some(row)))
                .collect(),
            at,
            first_is_apart: false,
            height,
        };
        let (response, to) = list.show(ui, self.palette);
        takes_keyboard(ui, &response);
        if let Some(shown) = to.and_then(|to| path.get(to)) {
            self.commands.push(Command::ShowInPath(shown.clone()));
        }
    }

    /// The graph in `place`, to look at and to select a step in.
    fn graph(&mut self, ui: &mut egui::Ui, place: Rect) {
        let slot = View::slot(ui.ctx());
        let view: View = ui.data_mut(|d| d.remove_temp(slot)).unwrap_or_default();
        let (run, steps) = (self.view.run(), &self.view.workflow().steps);
        let selected = self.view.shown_step();
        let rows: Vec<(&str, Row)> = steps
            .iter()
            .map(|(id, step)| {
                let row = Row {
                    title: plain(ui, id),
                    kind: step.kind(),
                    state: run.step(id),
                };
                (id.as_str(), row)
            })
            .collect();
        let file = self.document.file().path.display().to_string();
        let shown = Canvas {
            slot: CANVAS,
            shown: &file,
            graph: self.document.graph(),
            cards: rows
                .iter()
                .map(|(id, row)| (*id, row.card(selected == Some(*id))))
                .collect(),
            selected,
            selected_link: None,
            fit: view.fit,
            reveal: false,
            keeps_arrows: true,
            exits: None,
        };
        let mut own = ui.new_child(egui::UiBuilder::new().max_rect(place));
        own.set_min_size(place.size());
        match canvas(&mut own, self.palette, &shown) {
            Some(CanvasEvent::Select(id)) => self.commands.push(Command::ShowStep(id)),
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

    /// How the run would end, if it has, and the selected step.
    fn selected(&mut self, ui: &mut egui::Ui) {
        let run = self.view.run();
        if let Some(end) = run.end() {
            self.end(ui, &end);
        }
        let (Some(shown), Some(id)) = (self.view.shown(), self.view.shown_step()) else {
            return;
        };
        let Some(step) = self.view.workflow().steps.get(id) else {
            return;
        };
        ui.push_id(self.selection_id(), |ui| match shown {
            // As it was then: its prompt and its attempt can differ now.
            Shown::Choice(index) => {
                let chosen = run.choices().get(*index).map(|choice| choice.exit);
                self.step(ui, self.view.shown_run(), id, step, chosen);
            }
            Shown::Step(_) => self.step(ui, run, id, step, None),
        });
        self.inputs(ui);
    }

    /// How the run would end, and why. For a screen reader it is a status that says
    /// all of it.
    fn end(&self, ui: &mut egui::Ui, end: &DryEnd) {
        let (icon, title) = match end {
            DryEnd::Completed => (Icon::Check, WOULD_COMPLETE),
            DryEnd::Failed { .. } | DryEnd::AgentLimit { .. } => (Icon::Cross, WOULD_FAIL),
        };
        let why = match end {
            DryEnd::Completed => Vec::new(),
            DryEnd::Failed {
                step,
                exit,
                running,
            } => {
                let exit = exit.as_str();
                let mut why = vec![format!(
                    "Step `{step}` ended with `{exit}`, and no link leads on from there."
                )];
                if !running.is_empty() {
                    let names: Vec<_> = running.iter().map(|id| format!("`{id}`")).collect();
                    let names = names.join(", ");
                    why.push(format!("Still running then, and would finish: {names}"));
                }
                why
            }
            DryEnd::AgentLimit { step } => vec![format!(
                "Step `{step}` needs an agent, but no agent start is left."
            )],
        };
        let status = ui.scope(|ui| {
            icon_line(ui, self.palette, icon, title, Weight::Strong);
            for sentence in &why {
                self.text(ui, sentence);
            }
        });
        status.response.widget_info(|| {
            let mut all = title.to_string();
            if !why.is_empty() {
                all = plain(ui, &format!("{title}. {}", why.join(" ")));
            }
            WidgetInfo::labeled(Role::Status, ui.is_enabled(), all)
        });
        if self.view.shown().is_some() {
            ui.separator();
        }
    }

    /// The step `id` as it stands in `run`, or as it stood before it was `chosen`
    /// how it ends.
    fn step(
        &mut self,
        ui: &mut egui::Ui,
        run: &DryRun,
        id: &str,
        step: &Step,
        chosen: Option<Exit>,
    ) {
        let ink = rgb(self.palette.m3.on_surface);
        let name = written_out(ui.ctx(), &FontId::proportional(text_size::LARGE), id);
        paragraph(ui, &name, text_size::LARGE, ink);
        if let Some(exit) = chosen {
            self.heading(ui, RESULT);
            let (icon, _) = look(StepState::Finished(exit));
            let text = format!("Chosen: {}", exit.as_str());
            icon_line(ui, self.palette, icon, &text, Weight::Regular);
        } else if run.open_steps().contains(&id) {
            self.heading(ui, RESULT);
            self.results(ui, step);
        } else {
            let (state, icon, _) = standing(run.step(id));
            icon_line(ui, self.palette, icon, state, Weight::Regular);
        }

        // Below the results, which so are in one place for every kind of step.
        let (icon, what, _) = what_it_does(self.view.workflow(), step);
        self.remark(ui, icon, &what);
        if let Some((attempt, most)) = run.attempt(id) {
            self.text(ui, &format!("attempt {attempt} of {most}"));
        }

        let (label, is_told_more) = match step {
            Step::Agent { .. } => (PROMPT, false),
            Step::Command { .. } | Step::Check { run: Some(_), .. } => (COMMAND, false),
            Step::Check { run: None, .. } => (PROMPT, true),
            Step::Approval { .. } => (MESSAGE, false),
        };
        let text = match run.text(id, &self.document.dry_run_inputs()) {
            Ok(text) => text.unwrap_or_default(),
            Err(why) => why.to_string(),
        };
        self.heading(ui, label);
        self.text_box(ui, label, &text);
        if is_told_more {
            self.text(ui, VERDICT);
        }
    }

    /// The command, prompt or message `text`, which is named `label`. One that is
    /// longer than its box is a stop for Tab, where keys scroll it.
    fn text_box(&mut self, ui: &mut egui::Ui, label: &str, text: &str) {
        // In a very low pane no key would reach the end of a higher box.
        let in_sight = ui.clip_rect().shrink(space::SM).height();
        let mut area = ScrollArea::vertical()
            .id_salt("text")
            .max_height(TEXT_HEIGHT.min(in_sight))
            .auto_shrink([false, true]);
        // Where the keys of the last frame led.
        let id = ui.make_persistent_id("text box");
        if let Some(offset) = ui.data_mut(|d| d.remove_temp(id)) {
            area = area.vertical_scroll_offset(offset);
        }
        let area = area.show(ui, |ui| literal(ui, self.palette, text));
        let page = area.inner_rect.height();
        let end = area.content_size.y - page;
        // Less than a point is only rounding.
        if end < 1.0 {
            return;
        }
        let place = ui.interact(area.inner_rect, id, Sense::focusable_noninteractive());
        place.widget_info(|| WidgetInfo::labeled(Role::ScrollView, ui.is_enabled(), label));
        takes_keyboard(ui, &place);
        self.is_step_entered |= place.gained_focus();
        paint_focus_ring(ui, &place, CornerRadius::same(radius::SM), self.palette);
        if !place.has_focus() {
            return;
        }
        keep_arrows(ui, id);
        let keys = plain_keys(ui);
        if keys.is_empty() {
            return;
        }
        let by_page = page * SCROLL_PAGE;
        let mut to = area.state.clamped_offset().y;
        for key in keys {
            to = match key {
                Key::ArrowUp => to - SCROLL_LINE,
                Key::ArrowDown => to + SCROLL_LINE,
                Key::PageUp => to - by_page,
                Key::PageDown => to + by_page,
                Key::Home => 0.0,
                Key::End => end,
                _ => to,
            }
            .clamp(0.0, end);
        }
        ui.data_mut(|d| d.insert_temp(id, to));
        ui.ctx().request_repaint();
    }

    /// A button for each way in which `step` can end.
    fn results(&mut self, ui: &mut egui::Ui, step: &Step) {
        // The first click was for the step before, which had its buttons here. A key
        // that is held was pressed for something else too.
        let key = key_press(ui.ctx());
        let is_repeated = is_multiple_click(ui.ctx()) || key == Some(true);
        let slot = View::slot(ui.ctx());
        let view: View = ui.data(|d| d.get_temp(slot)).unwrap_or_default();
        let now = (ui.ctx().viewport_id(), frame_nr(ui.ctx()));
        let is_next = view.focus_result == Some(now) && !self.is_covered;
        ui.horizontal_wrapped(|ui| {
            if is_next && ui.is_enabled() {
                // Before it is drawn, so that it gets the keys of this frame.
                let first = ui.next_auto_id();
                ui.memory_mut(|m| m.request_focus(first));
            }
            let mut buttons = Vec::new();
            for exit in step.exits() {
                let (icon, _) = look(StepState::Finished(*exit));
                let kind = ButtonKind::Tonal;
                let label = exit.as_str();
                let button = pane_button(ui, self.palette, kind, Some(icon), label, true);
                if button.clicked() && !is_repeated {
                    self.commands.push(Command::Choose {
                        exit: *exit,
                        by_key: key.is_some(),
                    });
                }
                buttons.push(button);
            }
            follow_arrows(ui, &buttons);
            // After the arrows, which can have moved it.
            self.is_step_entered |= buttons.iter().any(Response::gained_focus);
        });
    }

    /// The fields for the inputs, whose values the prompts show.
    fn inputs(&mut self, ui: &mut egui::Ui) {
        let inputs = &self.view.workflow().inputs;
        if inputs.is_empty() {
            return;
        }
        let mut values = self.document.dry_run_inputs();
        self.heading(ui, INPUTS);
        for (name, input) in inputs {
            let mut value = values.remove(name).unwrap_or_default();
            if self.input(ui, name, input, &mut value) {
                self.commands.push(Command::TypeInput(name.clone(), value));
            }
        }
    }

    /// The field for the input `name`. Returns whether `value` was changed.
    fn input(&mut self, ui: &mut egui::Ui, name: &str, input: &Input, value: &mut String) -> bool {
        let label = plain(ui, name);
        let rule = Some(if input.required {
            "Required"
        } else {
            "Optional"
        });
        // The same for every step, so that the focus stays.
        let id = Id::unique(("codemason_workflow_dry_run_input", name));
        let id = workflow_slot(ui.ctx(), id);
        // The label sits on the field's top edge.
        ui.add_space(space::XS);
        // By the default and not by the present text: the field must not change
        // while a person types in it.
        let default = input.default.as_deref().unwrap_or_default();
        let field = if fits_in_field(ui, default) {
            outlined_text_field_with_id(ui, self.palette, id, &label, value, rule, false)
        } else {
            let height = AREA_HEIGHT;
            outlined_text_area(ui, self.palette, id, &label, value, height, rule, false)
        };
        takes_keyboard(ui, &field);
        self.is_step_entered |= field.gained_focus();
        field.changed()
    }

    /// The name of what is below it.
    fn heading(&self, ui: &mut egui::Ui, text: &str) {
        let colour = rgb(self.palette.m3.on_surface_variant);
        paragraph(ui, text, text_size::SMALL, colour);
    }

    /// A plain sentence, with nothing in it hidden.
    fn text(&self, ui: &mut egui::Ui, text: &str) {
        let colour = rgb(self.palette.m3.on_surface_variant);
        paragraph(ui, &plain(ui, text), text_size::BODY, colour);
    }

    /// `text` after `icon`, wrapped, with nothing in it hidden.
    fn remark(&self, ui: &mut egui::Ui, icon: Icon, text: &str) {
        let text = plain(ui, text);
        let colour = rgb(self.palette.m3.on_surface);
        ui.horizontal_top(|ui| {
            ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
            ui.vertical(|ui| paragraph(ui, &text, text_size::BODY, colour));
        });
    }
}

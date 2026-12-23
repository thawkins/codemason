//! The questions of the workflow editor: what to do with unsaved changes, with a
//! file that has changed on disk, and whether to start a run.
//!
//! app-core owns the question (`App::workflow_question`) and carries out the
//! answer (`App::answer_workflow_question`). This draws it as a dialog in front
//! of the whole window, whichever tab is shown. It is one of the dialogs that
//! [`super::active`] puts in order, so it never covers another one that asks
//! something, or the other way round.
//!
//! The dialog is made of egui's own widgets and has the keyboard to itself: the
//! shell routes no key to the App while it [`is_in_front`]. The first focus is
//! on what loses nothing. Escape cancels; a click outside does nothing, because
//! it would drop what was typed for a run. While an answer is carried out the
//! dialog stays and takes no other one, and a failure is shown in it.
//!
//! One press never answers two questions: a question takes no answer in the
//! frame in which it comes up, a key that is held down does not count again
//! ([`drop_held_keys`]), and neither does the second click of a double click.
//!
//! What comes from a file is drawn literally and in full: no Markdown, no links,
//! no images, and characters that could hide something are written out.
//!
//! Dependencies: `egui`, `codemason-app-core` for the question,
//! `codemason_agent::workflow` for what a run is made of, and
//! [`crate::material`].

use std::collections::BTreeMap;

use codemason_agent::workflow::LoadedWorkflow;
use codemason_agent::workflow::render::visible;
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Asked, Next, Question};
use codemason_app_core::diff_view::FileDiff;
use codemason_app_core::workflow_editor::{Document, Input, Role, Step, Workflow};
use egui::{Id, Key, RichText, ScrollArea};

use super::{ActiveDialog, material_hint, material_modal_framed};
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions_wrapped;
use crate::material::feedback::error_banner;
use crate::material::strip::{Weight, line, paragraph};
use crate::material::text_field::{outlined_text_area, outlined_text_field_with_id};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::panels::diff::full_diff_ui;

/// The title when there are unsaved changes.
pub const UNSAVED_TITLE: &str = "Unsaved changes";

/// The title when the file is not the one that was opened or saved last.
pub const CHANGED_TITLE: &str = "The file has changed";

/// The title when the file is gone.
pub const DELETED_TITLE: &str = "The file was deleted";

/// The title before a run.
pub const START_TITLE: &str = "Start this workflow?";

/// Saves, and then goes on.
pub const SAVE: &str = "Save";

/// Goes on without saving.
pub const DISCARD: &str = "Discard";

/// Replaces the file.
pub const OVERWRITE: &str = "Overwrite";

/// Replaces what is in the editor.
pub const LOAD_FROM_DISK: &str = "Load from disk";

/// Starts the run.
pub const START: &str = "Start";

/// Does nothing.
pub const CANCEL: &str = "Cancel";

/// Shown while the file is written.
pub const SAVING: &str = "Saving...";

/// Shown while the run is started.
pub const STARTING: &str = "Starting...";

/// Above what a person typed that is in neither side of the difference.
pub const LEFT_OUT: &str = "Not in this comparison, because it is not finished. \
                            `Load from disk` drops it:";

/// Width of the dialog with only a sentence in it, in points.
const NARROW: f32 = 480.0;

/// Width of the dialog with a difference or a list in it, in points.
const WIDE: f32 = 720.0;

/// Height of a field for an input with several lines, in points.
const AREA_HEIGHT: f32 = 96.0;

/// Most height of an error, in points. It scrolls then, so that the buttons stay
/// in sight.
const ERROR_HEIGHT: f32 = 96.0;

/// The least height of the difference, in points.
const DIFF_HEIGHT: f32 = 96.0;

/// How the question was drawn last.
#[derive(Debug, Clone, Copy, Default)]
struct Drawn {
    /// See [`Asked::number`].
    number: u64,
    is_busy: bool,
    /// The frame in which it came up, or could be answered again.
    since: u64,
}

/// The egui memory slot of [`Drawn`].
fn slot() -> Id {
    Id::unique("codemason_workflow_question")
}

/// Whether a question of the workflow editor is the dialog in front.
///
/// # Arguments
///
/// * `app` - the App whose dialogs are read.
#[must_use]
pub fn is_in_front(app: &App) -> bool {
    super::active(app) == Some(ActiveDialog::WorkflowQuestion)
}

/// Whether the question in front has not been drawn yet. What was typed until now
/// was typed without seeing it, so it still belongs to the prompt.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before [`show`].
/// * `app` - the App whose dialogs are read.
#[must_use]
pub(crate) fn has_just_come_up(ctx: &egui::Context, app: &App) -> bool {
    is_in_front(app) && ctx.data(|d| d.get_temp::<Drawn>(slot())).is_none()
}

/// Drop the presses of Enter, Space and Escape that come from a key that is held
/// down, while a question of the editor or about quitting is in front: answering
/// one can bring up the other.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before anything reads its keys.
/// * `app` - the App whose dialogs are read.
pub fn drop_held_keys(ctx: &egui::Context, app: &App) {
    if !is_in_front(app) && !app.quit_confirm_open {
        return;
    }
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: Key::Enter | Key::Space | Key::Escape,
                    pressed: true,
                    repeat: true,
                    ..
                }
            )
        });
    });
}

/// Forget the dialog, which is not drawn now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(super) fn reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<Drawn>(slot()));
}

/// Draw the question of the workflow editor and carry out the answer. Without a
/// question nothing is drawn.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App that asks.
/// * `palette` - the colours.
pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette) {
    let frame = ctx.cumulative_frame_nr();
    let Some(asked) = app.workflow_question() else {
        return;
    };
    let last = ctx.data(|d| d.get_temp::<Drawn>(slot()));
    let last = last.filter(|it| (it.number, it.is_busy) == (asked.number, asked.is_busy));
    let since = last.map_or(frame, |it| it.since);
    let editor = &app.workflow_editor;
    let mut dialog = Dialog {
        asked,
        document: editor.document.as_ref(),
        error: editor.error.as_deref(),
        palette,
        inputs: match asked.question {
            Question::Start { inputs, .. } => inputs.clone(),
            Question::Unsaved(_) | Question::Changed { .. } => BTreeMap::new(),
        },
        is_typed: false,
        first: None,
        is_new: last.is_none(),
        answer: None,
    };
    let (id, title, width) = match asked.question {
        Question::Unsaved(_) => ("codemason_workflow_unsaved", UNSAVED_TITLE, NARROW),
        Question::Changed { on_disk, .. } => {
            let title = match on_disk {
                Some(_) => CHANGED_TITLE,
                None => DELETED_TITLE,
            };
            ("codemason_workflow_changed", title, WIDE)
        }
        Question::Start { .. } => ("codemason_workflow_start", START_TITLE, WIDE),
    };
    let (modal, _) = material_modal_framed(
        ctx,
        palette,
        id,
        title,
        width,
        None,
        &mut dialog,
        |ui, dialog| dialog.body(ui),
        |ui, dialog| dialog.footer(ui),
    );
    let Dialog {
        inputs,
        is_typed,
        mut answer,
        ..
    } = dialog;
    let drawn = Drawn {
        number: asked.number,
        is_busy: asked.is_busy,
        since,
    };
    ctx.data_mut(|d| d.insert_temp(slot(), drawn));
    let is_second_click = ctx.input(|i| {
        let button = egui::PointerButton::Primary;
        i.pointer.button_double_clicked(button) || i.pointer.button_triple_clicked(button)
    });
    if is_second_click {
        answer = None;
    }
    if !modal.any_popup_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some(Answer::Cancel);
    }
    if since == frame {
        // What was pressed was meant for what was in front before.
        answer = None;
        ctx.request_repaint();
    }
    if is_typed
        && let Some(Question::Start { inputs: kept, .. }) = &mut app.workflow_editor.question
    {
        *kept = inputs;
    }
    if let Some(answer) = answer {
        app.answer_workflow_question(answer);
        ctx.request_repaint();
    }
}

/// The question while it is drawn.
struct Dialog<'a> {
    asked: Asked<'a>,
    document: Option<&'a Document>,
    error: Option<&'a str>,
    palette: &'a Palette,
    /// The inputs of the run, to type in.
    inputs: BTreeMap<String, String>,
    /// Whether something was typed in them.
    is_typed: bool,
    /// The field that gets the first focus.
    first: Option<Id>,
    /// Whether the question has just come up, so that the first focus is due.
    is_new: bool,
    /// What the person chose.
    answer: Option<Answer>,
}

impl Dialog<'_> {
    /// What is asked, above the buttons.
    fn body(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = space::SM;
        // The area around it scrolls. With an end, egui draws the rows beyond it
        // over each other.
        let end = ui.max_rect().bottom();
        ui.set_max_height(f32::INFINITY);
        match self.asked.question {
            Question::Unsaved(next) => self.unsaved(ui, next),
            Question::Changed { on_disk, diff } => {
                self.changed(ui, on_disk.is_some(), diff, end);
            }
            Question::Start { loaded, .. } => self.start(ui, loaded),
        }
    }

    /// The name of the open workflow.
    fn name(&self) -> &str {
        self.document.map_or("", |it| &it.file().name)
    }

    fn unsaved(&self, ui: &mut egui::Ui, next: &Next) {
        let goes_on = match next {
            Next::Close => "before you close it".to_string(),
            Next::Open(name) => format!("before you open `{}`", visible(name)),
            Next::New(name) => format!("before you make `{}`", visible(name)),
            Next::Quit => "before you quit".to_string(),
        };
        let name = visible(self.name());
        let text = format!("`{name}` has changes that are not saved. Save them {goes_on}?");
        self.remark(ui, Icon::Edit, &text);
    }

    /// `end` is where the difference has to end to need no other scrolling.
    fn changed(&self, ui: &mut egui::Ui, is_there: bool, diff: &FileDiff, end: f32) {
        let name = visible(self.name());
        let (text, legend) = if is_there {
            (
                format!(
                    "Something else has changed the file of `{name}` since you opened or saved \
                     it. Nothing was written."
                ),
                "Lines with - are in the file, lines with + are in the editor.",
            )
        } else {
            (
                format!(
                    "The file of `{name}` is gone. Nothing was written. `Overwrite` makes the \
                     file again."
                ),
                "Lines with + are in the editor.",
            )
        };
        self.remark(ui, Icon::Warning, &text);
        let left_out = self.document.map(Document::left_out).unwrap_or_default();
        if !left_out.is_empty() {
            self.remark(ui, Icon::Edit, LEFT_OUT);
            for text in &left_out {
                self.literal(ui, text);
            }
        }
        self.text(ui, legend);
        ScrollArea::both()
            .id_salt("workflow_question_difference")
            .max_height((end - ui.cursor().top()).max(DIFF_HEIGHT))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                scroll_with_keys(ui);
                full_diff_ui(ui, diff, self.palette);
            });
    }

    fn start(&mut self, ui: &mut egui::Ui, loaded: &LoadedWorkflow) {
        scroll_with_keys(ui);
        let workflow = &loaded.workflow;
        let name = visible(&workflow.name);
        self.text(
            ui,
            &format!("`{name}` runs the steps below. Nothing runs before you press Start."),
        );
        for issue in &loaded.warnings {
            let step = issue.step.as_ref().map(|id| format!("step {id}: "));
            let text = format!("Warning: {}{}", step.unwrap_or_default(), issue.message);
            self.remark(ui, Icon::Warning, &visible(&text));
        }
        if !workflow.inputs.is_empty() {
            self.heading(ui, "Inputs");
            for (name, input) in &workflow.inputs {
                self.input(ui, name, input);
            }
        }
        self.heading(ui, "Steps");
        for id in workflow.step_order() {
            if let Some(step) = workflow.steps.get(id) {
                self.step(ui, workflow, id, step);
            }
        }
    }

    /// The field for the input `name`.
    fn input(&mut self, ui: &mut egui::Ui, name: &str, input: &Input) {
        let text = self.inputs.entry(name.to_string()).or_default();
        let is_missing = input.required && text.is_empty();
        let is_bad = is_missing && self.error.is_some();
        let label = visible(name);
        let rule = if input.required {
            "Required"
        } else {
            "Optional"
        };
        let id = Id::unique(("codemason_workflow_input", name));
        let palette = self.palette;
        // The label sits on the field's top edge.
        ui.add_space(space::XS);
        let is_busy = self.asked.is_busy;
        let before = text.clone();
        let is_long = |text: &String| text.contains('\n');
        let response = ui
            .add_enabled_ui(!is_busy, |ui| {
                if input.default.as_ref().is_some_and(is_long) {
                    let height = AREA_HEIGHT;
                    outlined_text_area(ui, palette, id, &label, text, height, Some(rule), is_bad)
                } else {
                    outlined_text_field_with_id(ui, palette, id, &label, text, Some(rule), is_bad)
                }
            })
            .inner;
        self.is_typed |= *text != before;
        if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            // Enter ends the typing in egui. It must not start anything, so the
            // focus stays here.
            response.request_focus();
        }
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if self.first.is_none() || (is_bad && self.is_new) {
            self.first = Some(response.id);
        }
    }

    /// One step: what it does, and its command or question in full.
    fn step(&self, ui: &mut egui::Ui, workflow: &Workflow, id: &str, step: &Step) {
        let agent = |name: &str| match workflow.roles.get(name) {
            Some(Role { agent, model }) => {
                let model = model.as_ref().map(|it| format!(" on {it}"));
                format!("agent {agent}{}", model.unwrap_or_default())
            }
            None => format!("unknown role {name}"),
        };
        let (icon, what, text) = match step {
            Step::Agent { role, .. } => (Icon::Agent, agent(role), None),
            Step::Command { run, .. } => (Icon::Command, "command".to_string(), Some(run)),
            Step::Check {
                role, run, repeat, ..
            } => {
                let by = match (run, role) {
                    (Some(_), _) => "command".to_string(),
                    (None, Some(role)) => agent(role),
                    (None, None) => "nothing to run".to_string(),
                };
                let again = repeat.as_ref().map(|repeat| {
                    let most = repeat.max_attempts;
                    format!(", repeats from {} up to {most} attempts", repeat.from)
                });
                let what = format!("check by {by}{}", again.unwrap_or_default());
                (Icon::Search, what, run.as_ref())
            }
            Step::Approval { message } => {
                let what = "asks you to approve".to_string();
                (Icon::Tasks, what, Some(message))
            }
        };
        self.remark(ui, icon, &visible(&format!("{id}: {what}")));
        if let Some(text) = text {
            self.literal(ui, text);
        }
    }

    /// The reason of a failure or what is being done, and the buttons.
    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(space::MD);
        if let Some(why) = self.error {
            ScrollArea::vertical()
                .id_salt("workflow_question_error")
                .max_height(ERROR_HEIGHT)
                .show(ui, |ui| {
                    error_banner(
                        ui,
                        self.palette,
                        &format!("Error: {}", visible(why)),
                        |_| (),
                    )
                });
            ui.add_space(space::SM);
        }
        if self.asked.is_busy {
            let text = match self.asked.question {
                Question::Unsaved(_) | Question::Changed { .. } => SAVING,
                Question::Start { .. } => STARTING,
            };
            self.remark(ui, Icon::Loop, text);
        }
        let has_field = self.first.is_some();
        // The first one is at the right edge. The flag is for the first focus.
        let buttons: &[_] = match self.asked.question {
            Question::Unsaved(_) => &[
                (SAVE, ButtonKind::Filled, Answer::Save, true),
                (DISCARD, ButtonKind::Outlined, Answer::Discard, false),
                (CANCEL, ButtonKind::Text, Answer::Cancel, false),
            ],
            Question::Changed { on_disk, .. } => {
                let all = &[
                    (
                        LOAD_FROM_DISK,
                        ButtonKind::Outlined,
                        Answer::LoadFromDisk,
                        false,
                    ),
                    (OVERWRITE, ButtonKind::Outlined, Answer::Overwrite, false),
                    (CANCEL, ButtonKind::Text, Answer::Cancel, true),
                ];
                // There is nothing to load from a file that is gone.
                if on_disk.is_some() { all } else { &all[1..] }
            }
            Question::Start { .. } => &[
                (START, ButtonKind::Filled, Answer::Start, false),
                (CANCEL, ButtonKind::Text, Answer::Cancel, !has_field),
            ],
        };
        // Around the row and not around each button: the row could not wrap then.
        ui.add_enabled_ui(!self.asked.is_busy, |ui| {
            dialog_actions_wrapped(ui, |ui| {
                for &(label, kind, answer, is_first) in buttons {
                    let response = button(ui, self.palette, kind, None, label);
                    if is_first && self.first.is_none() {
                        self.first = Some(response.id);
                    }
                    if response.clicked() {
                        self.answer = Some(answer);
                    }
                }
            });
        });
        if self.is_new
            && !self.asked.is_busy
            && let Some(first) = self.first
        {
            ui.memory_mut(|m| m.request_focus(first));
        }
        ui.add_space(space::SM);
        let hint = match self.asked.question {
            Question::Unsaved(_) => "Esc cancels",
            Question::Changed { .. } | Question::Start { .. } => {
                "Page Up and Page Down scroll  Esc cancels"
            }
        };
        material_hint(ui, self.palette, hint);
    }

    /// `text` after `icon`, wrapped.
    fn remark(&self, ui: &mut egui::Ui, icon: Icon, text: &str) {
        let colour = rgb(self.palette.m3.on_surface);
        ui.horizontal_top(|ui| {
            ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
            ui.vertical(|ui| paragraph(ui, text, text_size::BODY, colour));
        });
    }

    /// A plain sentence.
    fn text(&self, ui: &mut egui::Ui, text: &str) {
        let colour = rgb(self.palette.m3.on_surface_variant);
        paragraph(ui, text, text_size::BODY, colour);
    }

    fn heading(&self, ui: &mut egui::Ui, text: &str) {
        ui.add_space(space::SM);
        let colour = rgb(self.palette.m3.on_surface);
        line(
            ui,
            self.palette,
            text,
            text_size::BODY,
            colour,
            Weight::Strong,
        );
    }

    /// Text from the file, with all its lines, in a box of its own.
    fn literal(&self, ui: &mut egui::Ui, text: &str) {
        let m3 = &self.palette.m3;
        egui::Frame::new()
            .fill(rgb(m3.surface_container_low))
            .corner_radius(radius::SM)
            .inner_margin(space::SM)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = RichText::new(visible(text)).monospace();
                ui.add(egui::Label::new(text.color(rgb(m3.on_surface))).wrap());
            });
    }
}

/// Scroll the area around `ui` with Page Up and Page Down, and sideways with
/// Shift: what is listed has no control that could get the focus.
fn scroll_with_keys(ui: &egui::Ui) {
    let page = ui.clip_rect().size() * 0.8;
    let (by, is_sideways) = ui.input(|i| {
        let presses = |key| i.num_presses(key) as f32;
        let by = presses(Key::PageUp) - presses(Key::PageDown);
        (by, i.modifiers.shift)
    });
    if by != 0.0 {
        let by = if is_sideways {
            egui::vec2(by * page.x, 0.0)
        } else {
            egui::vec2(0.0, by * page.y)
        };
        ui.scroll_with_delta(by);
    }
}

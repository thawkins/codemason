//! The questions of the workflow editor: what to do with unsaved changes, with a
//! file that has changed on disk, and whether to start a run.
//!
//! app-core owns the question (`App::workflow_question`) and carries out the
//! answer (`App::answer_workflow_question`). This draws it as a dialog in front
//! of the whole window, whichever tab is shown. It is one of the dialogs that
//! [`super::active`] puts in order, so it never covers another one that asks
//! something, or the other way round. That of a workflow with a window of its own is
//! drawn there, and stops only that window.
//!
//! The dialog is made of egui's own widgets and has the keyboard to itself: the
//! shell routes no key to the App while it [`is_in_front`]. The first focus is
//! on what loses nothing. Escape cancels; a click outside does nothing, because
//! it would drop what was typed for a run. While an answer is carried out the
//! dialog stays and takes no other one, and a failure is shown in it.
//!
//! One press never answers two questions: a question takes no answer in the
//! frame in which it comes up, a key that is held down does not count again
//! ([`drop_held_keys`]), and neither does the second click of a double click
//! (`answer_guard`).
//!
//! What comes from a file is drawn literally and in full: no Markdown, no links,
//! no images, and characters that could hide something are written out.
//!
//! Dependencies: `egui`, `codemason-app-core` for the question,
//! `codemason_agent::workflow` for what a run is made of, and
//! [`crate::material`].

use std::collections::BTreeMap;

use codemason_agent::workflow::{LoadedWorkflow, render};
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Asked, Next, Question};
use codemason_app_core::diff_view::FileDiff;
use codemason_app_core::workflow_editor::{
    Document, Input, Role, Step, Workflow, asked_for, condition_words,
};
use egui::{FontId, Id, Key, ScrollArea};

use super::{
    ActiveDialog, Headline, answer_guard, has_own_keyboard, material_hint, material_modal_framed,
    workflow_cancel,
};
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions_wrapped;
use crate::material::feedback::error_banner;
use crate::material::literal::literal;
use crate::material::strip::{Weight, line, paragraph};
use crate::material::text_field::{fits_in_field, outlined_text_area, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::panels::diff::full_diff_ui;
use crate::workflow_slot::workflow_slot;
use crate::written_out::written_out;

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

/// The memory slot of the question for [`answer_guard`].
fn slot(ctx: &egui::Context) -> Id {
    // Each workflow counts its questions for itself.
    workflow_slot(ctx, Id::unique("codemason_workflow_question"))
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
/// was typed without seeing it, so it still belongs to the prompt. It is drawn in
/// the main window, also when the prompt is that of another one.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before [`show`].
/// * `app` - the App whose dialogs are read.
#[must_use]
pub(crate) fn has_just_come_up(ctx: &egui::Context, app: &App) -> bool {
    is_in_front(app)
        && answer_guard::shown(ctx, slot(ctx)).is_none()
        && answer_guard::shown_in_main(ctx, slot(ctx)).is_none()
}

/// Drop the presses of Enter, Space and Escape that come from a key that is held
/// down, while a question of the editor, about quitting or about cancelling a run is
/// in front: answering one can bring up the other, and the key that has pressed
/// `Cancel run` would confirm that.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before anything reads its keys.
/// * `app` - the App whose dialogs are read.
pub fn drop_held_keys(ctx: &egui::Context, app: &App) {
    if has_own_keyboard(app) || app.quit_confirm_open || workflow_cancel::is_open(ctx) {
        drop_repeated(ctx);
    }
}

/// [`drop_held_keys`], whatever is in front.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before anything reads its keys.
pub(crate) fn drop_repeated(ctx: &egui::Context) {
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
pub(crate) fn reset(ctx: &egui::Context) {
    answer_guard::forget(ctx, slot(ctx));
}

/// What [`answer_guard`] knows the question as. It is another one again once it can be
/// answered again.
fn guarded(asked: &Asked<'_>) -> u64 {
    asked.number * 2 + u64::from(asked.is_busy)
}

/// Whether the window being drawn did not show the question of the current workflow in
/// its last frame, so that what was typed and clicked since was not meant for it.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before [`show`].
/// * `asked` - the question.
pub(crate) fn is_unseen(ctx: &egui::Context, asked: &Asked<'_>) -> bool {
    answer_guard::shown(ctx, slot(ctx)) != Some(guarded(asked))
}

/// Whether a press of Escape has taken the focus from the dialog: egui does that at
/// each one, also when the key is still held from the dialog before.
pub(super) fn is_focus_lost(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_down(Key::Escape)) && ctx.memory(|memory| memory.focused().is_none())
}

/// Forget the dialog of the workflow that was noted last ([`workflow_slot`]), which is
/// closed for good. It was drawn in the main window or in its own.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
/// * `window` - the window of the workflow.
pub(crate) fn forget(ctx: &egui::Context, window: egui::ViewportId) {
    for window in [egui::ViewportId::ROOT, window] {
        answer_guard::forget_in(ctx, window, slot(ctx));
    }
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
    let Some(asked) = app.workflow_question() else {
        return;
    };
    let guard = answer_guard::draw(ctx, slot(ctx), guarded(&asked));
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
        is_first_missing: false,
        is_new: guard.is_new || is_focus_lost(ctx),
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
        Headline::Plain,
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
    if !guard.takes_clicks {
        answer = None;
    }
    let is_cancelled = !modal.any_popup_open && ctx.input(|i| i.key_pressed(Key::Escape));
    if is_cancelled && guard.takes_keys {
        answer = Some(Answer::Cancel);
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
    /// Whether that is a required input without a value, which was refused.
    is_first_missing: bool,
    /// Whether the first focus is due, because the question has just come up.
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
            Question::Start {
                loaded, unpriced, ..
            } => self.start(ui, loaded, unpriced),
        }
    }

    /// The name of the open workflow.
    fn name(&self) -> &str {
        self.document.map_or("", |it| &it.file().name)
    }

    fn unsaved(&self, ui: &mut egui::Ui, next: &Next) {
        let goes_on = match next {
            Next::Close => "before you close it".to_string(),
            Next::Open(name) => format!("before you open `{name}`"),
            Next::New(name) => format!("before you make `{name}`"),
            Next::CloseWindow => "before you close its window".to_string(),
            Next::Quit => "before you quit".to_string(),
        };
        let name = self.name();
        let text = format!("`{name}` has changes that are not saved. Save them {goes_on}?");
        self.remark(ui, Icon::Edit, &text);
    }

    /// `end` is where the difference has to end to need no other scrolling.
    fn changed(&self, ui: &mut egui::Ui, is_there: bool, diff: &FileDiff, end: f32) {
        let name = self.name();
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

    fn start(&mut self, ui: &mut egui::Ui, loaded: &LoadedWorkflow, unpriced: &[String]) {
        scroll_with_keys(ui);
        let workflow = &loaded.workflow;
        let name = &workflow.name;
        self.text(
            ui,
            &format!("`{name}` runs the steps below. Nothing runs before you press Start."),
        );
        if !workflow.inputs.is_empty() {
            self.heading(ui, "Inputs");
            for (name, input) in &workflow.inputs {
                self.input(ui, name, input);
            }
        }
        for line in render::cost_limit(workflow, unpriced).lines() {
            if !line.is_empty() {
                self.text(ui, line);
            }
        }
        // They come last, so that a long list does not hide what runs.
        match loaded.warnings.len() {
            0 => {}
            1 => self.remark(ui, Icon::Warning, "1 warning is listed below the steps"),
            count => {
                let text = format!("{count} warnings are listed below the steps");
                self.remark(ui, Icon::Warning, &text);
            }
        }
        self.heading(ui, "Steps");
        for id in workflow.step_order() {
            if let Some(step) = workflow.steps.get(id) {
                self.step(ui, workflow, id, step);
                self.teammates(ui, loaded, step);
            }
        }
        if !loaded.warnings.is_empty() {
            self.heading(ui, "Warnings");
        }
        for issue in &loaded.warnings {
            let step = issue.step.as_ref().map(|id| format!("step {id}: "));
            let text = format!("Warning: {}{}", step.unwrap_or_default(), issue.message);
            self.remark(ui, Icon::Warning, &text);
        }
    }

    /// The field for the input `name`.
    fn input(&mut self, ui: &mut egui::Ui, name: &str, input: &Input) {
        let text = self.inputs.entry(name.to_string()).or_default();
        let is_missing = input.required && text.is_empty();
        let is_bad = is_missing && self.error.is_some();
        let label = written_out(ui.ctx(), &FontId::proportional(text_size::BODY), name);
        let rule = if input.required {
            "Required"
        } else {
            "Optional"
        };
        let id = workflow_slot(ui.ctx(), Id::unique(("codemason_workflow_input", name)));
        let palette = self.palette;
        // The label sits on the field's top edge.
        ui.add_space(space::XS);
        let is_busy = self.asked.is_busy;
        let before = text.clone();
        // By the default and not by the present text: the field must not change
        // while a person types in it.
        let default = input.default.as_deref().unwrap_or_default();
        let is_long = !fits_in_field(ui, default);
        let response = ui
            .add_enabled_ui(!is_busy, |ui| {
                if is_long {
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
        if self.first.is_none() || (is_bad && self.is_new && !self.is_first_missing) {
            self.first = Some(response.id);
            self.is_first_missing = is_bad;
            if self.is_new {
                // It gets the focus after this frame, and egui does not call
                // that gained.
                response.scroll_to_me(None);
            }
        }
        // The field cannot show these, and it must keep the value.
        let font = FontId::proportional(text_size::BODY);
        if written_out(ui.ctx(), &font, text) != *text {
            let text = text.clone();
            self.text(ui, "With its hidden characters written out:");
            self.literal(ui, &text);
        }
    }

    /// The teammates of a Team step's blueprint, each with its agent: what starts.
    fn teammates(&self, ui: &mut egui::Ui, loaded: &LoadedWorkflow, step: &Step) {
        let Step::Team { blueprint, .. } = step else {
            return;
        };
        let Some(found) = loaded.blueprints.get(blueprint) else {
            return;
        };
        for mate in found.teammates() {
            let text = format!("teammate {}, agent {}", mate.name, mate.agent);
            self.remark(ui, Icon::Agent, &text);
        }
    }

    /// One step: what it does, and its command or question in full.
    fn step(&self, ui: &mut egui::Ui, workflow: &Workflow, id: &str, step: &Step) {
        let (icon, what, text) = what_it_does(workflow, step);
        self.remark(ui, icon, &format!("{id}: {what}"));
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
                    let font = FontId::proportional(text_size::BODY);
                    let why = written_out(ui.ctx(), &font, why);
                    error_banner(ui, self.palette, &format!("Error: {why}"), |_| ())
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

    /// `text` after `icon`, wrapped, with nothing in it hidden.
    fn remark(&self, ui: &mut egui::Ui, icon: Icon, text: &str) {
        let text = written_out(ui.ctx(), &FontId::proportional(text_size::BODY), text);
        let colour = rgb(self.palette.m3.on_surface);
        ui.horizontal_top(|ui| {
            ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
            ui.vertical(|ui| paragraph(ui, &text, text_size::BODY, colour));
        });
    }

    /// A plain sentence, with nothing in it hidden.
    fn text(&self, ui: &mut egui::Ui, text: &str) {
        let text = written_out(ui.ctx(), &FontId::proportional(text_size::BODY), text);
        let colour = rgb(self.palette.m3.on_surface_variant);
        paragraph(ui, &text, text_size::BODY, colour);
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
        literal(ui, self.palette, text);
    }
}

/// What `step` does, in words, with its icon.
///
/// # Arguments
///
/// * `workflow` - the workflow with its roles.
/// * `step` - one of its steps.
///
/// # Returns
///
/// The icon, the words, which can hold names from the file, and the command or
/// message of the step as it is there. An agent's prompt is not given.
pub(crate) fn what_it_does<'a>(
    workflow: &Workflow,
    step: &'a Step,
) -> (Icon, String, Option<&'a str>) {
    let agent = |name: &str| match workflow.roles.get(name) {
        Some(Role { agent, model }) => {
            let model = model.as_ref().map(|it| format!(" on {it}"));
            format!("agent {agent}{}", model.unwrap_or_default())
        }
        None => format!("unknown role {name}"),
    };
    match step {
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
            (Icon::Search, what, run.as_deref())
        }
        Step::Foreach {
            items,
            max_items,
            parallel,
            role,
            run,
            ..
        } => {
            let by = match (run, role) {
                (Some(_), _) => "command".to_string(),
                (None, Some(role)) => agent(role),
                (None, None) => "nothing to run".to_string(),
            };
            let at_once = parallel.unwrap_or(1);
            let what = format!(
                "for each item of {items}: {by}, up to {max_items} times, {at_once} at once"
            );
            (Icon::Loop, what, run.as_deref())
        }
        Step::Team {
            blueprint, model, ..
        } => {
            let model = model.as_ref().map(|it| format!(" on {it}"));
            let what = format!("team of blueprint {blueprint}{}", model.unwrap_or_default());
            (Icon::Template, what, None)
        }
        Step::Desktop { goal, app, .. } => {
            let what =
                format!("acts in the shared window {app}, asking you before each action, until");
            (Icon::Eye, what, Some(goal))
        }
        Step::Condition {
            value,
            field,
            compare,
            with,
        } => {
            let words = condition_words(value, field.as_deref(), *compare, with);
            (Icon::Merge, format!("goes on by whether {words}"), None)
        }
        Step::Ask { message, fields } => {
            let what = format!("asks you for: {}", asked_for(fields));
            (Icon::Tasks, what, Some(message))
        }
        Step::Approval { message } => {
            let what = "asks you to approve".to_string();
            (Icon::Tasks, what, Some(message))
        }
    }
}

/// Scroll the area around `ui` with Page Up and Page Down, and sideways with
/// Shift: what is listed has no control that could get the focus.
pub(super) fn scroll_with_keys(ui: &egui::Ui) {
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

//! The question about all workflows with unsaved changes, before the app quits.
//!
//! app-core owns the question (`App::quit_workflows`) and carries out the answer
//! (`App::answer_quit_workflows`). It is drawn where the person has quit, and stops
//! every other window.
//!
//! As the questions of the workflow editor ([`super::workflow_editor`]) it is made of
//! egui's own widgets and has the keyboard to itself. The first focus is on what loses
//! nothing, Escape cancels, and a click outside does nothing. While the workflows are
//! being saved it stays and takes no other answer.
//!
//! Dependencies: `egui`, `codemason-app-core` for the question, and
//! [`crate::material`].

use codemason_app_core::app::{App, QuitWorkflowsAnswer};
use egui::{FontId, Id, Key};

use super::workflow_editor::{SAVING, is_focus_lost, scroll_with_keys};
use super::{Headline, answer_guard, material_hint, material_modal_framed};
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions_wrapped;
use crate::material::list::dense_detail_item;
use crate::material::strip::paragraph;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::written_out::written_out;

/// The title of the question.
pub const QUIT_WORKFLOWS_TITLE: &str = "Save your workflows before you quit?";

/// Saves each of them, and then goes on.
pub const SAVE_ALL: &str = "Save all";

/// Goes on without saving.
pub const DISCARD_ALL: &str = "Discard all";

/// Does not quit.
pub const CANCEL: &str = "Cancel";

/// Above the names.
const BODY: &str = "These workflows have changes that are not saved:";

/// Width of the dialog, in points.
const WIDTH: f32 = 480.0;

/// The memory slot of the question for [`answer_guard`].
fn slot() -> Id {
    Id::unique("codemason_quit_workflows")
}

/// Forget the dialog, which is not drawn now.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(super) fn reset(ctx: &egui::Context) {
    answer_guard::forget(ctx, slot());
}

/// What the dialog draws, and what comes of it.
struct Dialog<'a> {
    names: &'a [String],
    is_saving: bool,
    palette: &'a Palette,
    /// Whether the first focus is due.
    is_new: bool,
    answer: Option<QuitWorkflowsAnswer>,
}

/// Draw the question and carry out the answer.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App that asks.
///
/// # Returns
///
/// `true` while the question is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(asked) = app.quit_workflows() else {
        return false;
    };
    let palette = crate::palette::palette_for(app, ctx);
    let question = asked.number * 2 + u64::from(asked.is_saving);
    let guard = answer_guard::draw(ctx, slot(), question);
    let mut dialog = Dialog {
        names: &asked.names,
        is_saving: asked.is_saving,
        palette: &palette,
        is_new: guard.is_new || is_focus_lost(ctx),
        answer: None,
    };
    material_modal_framed(
        ctx,
        &palette,
        "codemason_quit_workflows_dialog",
        QUIT_WORKFLOWS_TITLE,
        WIDTH,
        Headline::Plain,
        &mut dialog,
        |ui, dialog| dialog.body(ui),
        |ui, dialog| dialog.footer(ui),
    );
    let mut answer = dialog.answer.filter(|_| guard.takes_clicks);
    if guard.takes_keys && ctx.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some(QuitWorkflowsAnswer::Cancel);
    }
    if let Some(answer) = answer {
        app.answer_quit_workflows(answer);
        ctx.request_repaint();
    }
    true
}

impl Dialog<'_> {
    /// The names, in the area that scrolls.
    fn body(&self, ui: &mut egui::Ui) {
        // With an end, egui draws the rows beyond it over each other.
        ui.set_max_height(f32::INFINITY);
        scroll_with_keys(ui);
        let colour = rgb(self.palette.m3.on_surface);
        paragraph(ui, BODY, text_size::BODY, colour);
        ui.add_space(space::SM);
        let font = FontId::proportional(text_size::BODY);
        for name in self.names {
            let name = written_out(ui.ctx(), &font, name);
            dense_detail_item(ui, self.palette, space::SM, &name, "");
        }
    }

    /// What is being done, and the answers.
    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(space::MD);
        if self.is_saving {
            let colour = rgb(self.palette.m3.on_surface);
            ui.horizontal(|ui| {
                ui.label(icon_label(ui.ctx(), Icon::Loop, text_size::LARGE, colour));
                paragraph(ui, SAVING, text_size::BODY, colour);
            });
        }
        // The first one is at the right edge.
        let answers = [
            (SAVE_ALL, ButtonKind::Filled, QuitWorkflowsAnswer::SaveAll),
            (
                DISCARD_ALL,
                ButtonKind::Outlined,
                QuitWorkflowsAnswer::DiscardAll,
            ),
            (CANCEL, ButtonKind::Text, QuitWorkflowsAnswer::Cancel),
        ];
        ui.add_enabled_ui(!self.is_saving, |ui| {
            dialog_actions_wrapped(ui, |ui| {
                for (label, kind, answer) in answers {
                    let response = button(ui, self.palette, kind, None, label);
                    if self.is_new && !self.is_saving && answer == QuitWorkflowsAnswer::SaveAll {
                        response.request_focus();
                    }
                    if response.clicked() {
                        self.answer = Some(answer);
                    }
                }
            });
        });
        ui.add_space(space::SM);
        let hint = "Page Up and Page Down scroll  Esc cancels";
        material_hint(ui, self.palette, hint);
    }
}

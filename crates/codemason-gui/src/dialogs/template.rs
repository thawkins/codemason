//! The Template dialog: picks a reusable prompt template and its arguments.
//!
//! The Insert tab's Template ([`crate::ribbon`]) opens it ([`open`]) because
//! applying a template needs two things a click cannot supply: which template,
//! and the text substituted for its `{{arguments}}` placeholder. [`show`]
//! draws a Material dialog with a list of the templates found for the focused
//! session's directory (personal and project), an outlined field for the
//! arguments, and Cancel and Apply buttons.
//!
//! Apply with a template selected closes the dialog and returns the rendered
//! text ([`TemplatePick`]) for the shell to hand to
//! [`codemason_app_core::app::App::apply_template`] - the same backend
//! `/template <name> <args>` reaches, so the prompt is filled and the report
//! written exactly as a typed command does, but nothing is parsed from a
//! command line and nothing is queued behind a running turn.
//!
//! Whether it is open, the highlight and the typed arguments are GUI state
//! (egui memory), not App state: no other frontend draws this dialog.
//!
//! Dependencies: `egui`, `codemason-app-core` (the App and the template
//! discovery), and this crate's Material components, list and palette.

use codemason_agent::template::discover_templates;
use codemason_app_core::app::App;
use egui::Id;

use crate::dialogs::{DIALOG_CHROME, body_height, material_hint};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::material::list::list_item;
use crate::material::text_field::outlined_text_field;
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const TEMPLATE_TITLE: &str = "Template";

/// Accessible label of the template list.
pub const TEMPLATES_LABEL: &str = "Templates";

/// Label of the arguments field, also its accessible name.
pub const ARGUMENTS_LABEL: &str = "Arguments";

/// Supporting text under the arguments field.
const ARGUMENTS_HINT: &str = "Replaces the template's {{arguments}} placeholder";

/// The button that applies the highlighted template.
pub const APPLY: &str = "Apply";

/// The button that closes the dialog without applying anything.
pub const CANCEL: &str = "Cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 520.0;

/// The share of the window the template list may take.
const LIST_SHARE: f32 = 0.5;

/// One chosen template: its name and its rendered text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatePick {
    /// The template's name, as the report names it.
    pub name: String,
    /// The template rendered with the typed arguments.
    pub text: String,
    /// The placeholders the template declares, for the report.
    pub placeholders: Vec<String>,
}

/// What the dialog holds while it is open.
#[derive(Debug, Clone, Default)]
struct State {
    /// The template names, sorted.
    names: Vec<String>,
    /// The highlight into `names`.
    selected: usize,
    /// The text substituted for `{{arguments}}`.
    arguments: String,
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_template_dialog")
}

/// The egui memory slot set by [`open`] until [`show`] focuses the list.
fn focus_id() -> Id {
    Id::unique("codemason_template_dialog_focus")
}

/// Open the dialog over the templates found for the focused session.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose working directory is scanned for templates.
pub fn open(ctx: &egui::Context, app: &App) {
    let found = discover_templates(&app.cwd_path);
    let mut names: Vec<String> = found.keys().cloned().collect();
    names.sort();
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                names,
                selected: 0,
                arguments: String::new(),
            },
        );
        d.insert_temp(focus_id(), true);
    });
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
/// * `app` - the App whose directory the templates are read from.
///
/// # Returns
///
/// The chosen template rendered with the typed arguments when Apply was chosen
/// this frame (the dialog is then closed), else `None`.
#[must_use = "the pick must be applied"]
pub fn show(ctx: &egui::Context, palette: &Palette, app: &App) -> Option<TemplatePick> {
    let mut state = ctx.data(|d| d.get_temp::<State>(state_id()))?;
    // Re-scan each frame: a template file may have been added since opening,
    // and the scan is a directory read of two known folders.
    let found = discover_templates(&app.cwd_path);
    let mut names: Vec<String> = found.keys().cloned().collect();
    names.sort();
    if names != state.names {
        state.names = names;
        state.selected = state.selected.min(state.names.len().saturating_sub(1));
    }

    let mut apply = false;
    let mut cancel = false;
    let mut clicked: Option<usize> = None;
    let modal = crate::dialogs::material_modal_response(
        ctx,
        palette,
        "codemason_template_modal",
        TEMPLATE_TITLE,
        WIDTH,
        |ui| {
            if state.names.is_empty() {
                material_hint(
                    ui,
                    palette,
                    "No templates found. Add .md files to ~/.codemason/templates/ or \
                     .codemason/templates/.",
                );
            } else {
                let height = body_height(ui.ctx(), LIST_SHARE, DIALOG_CHROME);
                material_hint(ui, palette, TEMPLATES_LABEL);
                ui.add_space(space::SM);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (index, name) in state.names.iter().enumerate() {
                                let hint = found.get(name).and_then(|t| t.description.as_deref());
                                let item = list_item(
                                    ui,
                                    palette,
                                    name,
                                    hint,
                                    None,
                                    index == state.selected,
                                );
                                if item.double_clicked() {
                                    clicked = Some(index);
                                    apply = true;
                                } else if item.clicked() {
                                    clicked = Some(index);
                                }
                            }
                        });
                    });
            }
            ui.add_space(space::LG);
            let field = outlined_text_field(
                ui,
                palette,
                ARGUMENTS_LABEL,
                &mut state.arguments,
                Some(ARGUMENTS_HINT),
                false,
            );
            if ui
                .ctx()
                .data_mut(|d| d.remove_temp::<bool>(focus_id()))
                .is_some()
            {
                field.request_focus();
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(space::LG);
            let ready = !state.names.is_empty();
            dialog_actions(ui, |ui| {
                let apply_button = ui
                    .add_enabled_ui(ready, |ui| {
                        button(ui, palette, ButtonKind::Filled, None, APPLY)
                    })
                    .inner;
                apply |= (apply_button.clicked() || entered) && ready;
                cancel |= button(ui, palette, ButtonKind::Text, None, CANCEL).clicked();
            });
        },
    );

    if let Some(index) = clicked {
        state.selected = index;
    }
    // Esc or a click outside cancels too.
    if apply || cancel || modal.should_close() {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        if !apply {
            return None;
        }
        let name = state.names.get(state.selected)?.clone();
        let template = found.get(&name)?;
        return Some(TemplatePick {
            text: template.apply_simple(&state.arguments),
            placeholders: template.placeholders.clone(),
            name,
        });
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}

//! The `/loop` setup dialog, over `App::loop_setup`.
//!
//! app-core runs the dialog as a key-driven form
//! (`handle_loop_setup_key` in `app/loop_dialog.rs`): Tab and Shift+Tab move
//! between the fields, Up/Down pick the agent or toggle checkpoints (and move
//! between text fields), Space toggles checkpoints, Enter validates and
//! starts the loop (a missing goal keeps the dialog open with an error) and
//! Esc cancels, keeping the values for the next `/loop`. The keys reach the
//! App through the router, as in the TUI.
//!
//! Each text field is a Material outlined field bound to the App's own
//! [`InputField`](codemason_app_core::input_field::InputField)
//! ([`outlined_bound_field`]), so egui edits it: a click or drag places the
//! caret and selects, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` / `Ctrl+V` work as in
//! any other text field. Which field the App thinks is active follows the
//! editor that has the focus, so the agent picker and the checkpoints chip
//! still act on the field the App was on when nothing is being typed into.
//!
//! The form is drawn as a Material dialog: the text fields are Material
//! outlined fields bound to the App's own `InputField`s
//! ([`outlined_bound_field`]), so egui edits them and a click or drag places
//! the caret and selects; the agent picker is a Material list with the
//! highlight on the selected agent, and the checkpoints switch is a filter
//! chip. Clicking an agent moves the agent highlight (the state Up/Down move);
//! clicking the chip moves to that field and sends Space. Start sends Enter and
//! Cancel sends Esc.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::{App, LoopSetupField};
use codemason_app_core::input_event::Key;

use super::{
    DIALOG_CHROME, body_height, material_actions, material_hint, material_modal, plain, send_key,
};
use crate::material::chip::{ChipKind, chip};
use crate::material::list::list_item;
use crate::material::text_field::{focus_led_by, outlined_bound_field};
use crate::metrics::{space, text_size};
use crate::palette::{palette_for, rgb};

/// Title and accessible label of the dialog (the TUI's border title).
pub const LOOP_TITLE: &str = "/loop setup";

/// The button that validates and starts the loop (Enter).
pub const START: &str = "Start";

/// The button that cancels, keeping the values (Esc).
pub const CANCEL: &str = "Cancel";

/// Accessible label of the agent list.
pub const AGENTS_LABEL: &str = "Loop agent";

/// The checkpoints toggle.
pub const CHECKPOINTS_LABEL: &str = "checkpoints";

/// Width of the dialog's content, in points.
const WIDTH: f32 = 480.0;

/// Tallest the agent list grows before it scrolls, in points.
const AGENT_LIST_HEIGHT: f32 = 3.0 * crate::material::list::TWO_LINE_HEIGHT;

/// Type this frame's pastes into the focused text field, as key presses.
///
/// app-core has no paste path for the form, so while a text field is active
/// each pasted character is sent as its own [`Key::Char`] through
/// `App::handle_key` ([`send_key`]): the same path as typing, and once.
/// Carriage returns are dropped, and line breaks and tabs become spaces,
/// since the fields are single lines and Enter would start the loop. On the
/// agent picker or the checkpoints toggle a paste is ignored: typed as keys
/// it would pick agents or toggle checkpoints. The paste is removed from the
/// input either way, so it never reaches the prompt behind the dialog.
///
/// A paste while one of the fields is being edited is the editor's own - egui
/// applies it at the caret and replaces the selection - so it is left alone
/// to avoid inserting it twice.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose active loop field is read.
pub fn prepare(ctx: &egui::Context, app: &App) {
    if ctx.text_edit_focused() {
        return;
    }
    let mut pasted = String::new();
    ctx.input_mut(|input| {
        input.events.retain(|event| match event {
            egui::Event::Paste(text) => {
                pasted.push_str(text);
                false
            }
            _ => true,
        });
    });
    let on_text_field = app.loop_setup.as_ref().is_some_and(|state| {
        TEXT_FIELDS
            .iter()
            .any(|(_, field)| *field == state.active_field)
    });
    if !on_text_field {
        return;
    }
    for c in pasted.chars().filter(|&c| c != '\r') {
        let c = if c == '\n' || c == '\t' { ' ' } else { c };
        send_key(ctx, plain(Key::Char(c)));
    }
}

/// The text fields in display order, with the TUI's labels.
const TEXT_FIELDS: [(&str, LoopSetupField); 7] = [
    ("goal", LoopSetupField::Goal),
    ("verify cmd", LoopSetupField::VerifyCmd),
    ("scope", LoopSetupField::Scope),
    ("read-only", LoopSetupField::ReadOnly),
    ("tools", LoopSetupField::ToolSet),
    ("max steps", LoopSetupField::MaxSteps),
    ("cost limit", LoopSetupField::CostLimit),
];

/// What a click in the dialog asks for.
enum Click {
    Agent(usize),
    Checkpoints,
}

/// The text field drawn under `label`, if the dialog has one.
///
/// The labels are the fields' accessible names, which is how a press reports
/// which field it hit. A label no text field carries - the agent list's, the
/// checkpoints chip's - names no field.
///
/// # Arguments
///
/// * `label` - the accessible name of the field a press landed on.
///
/// # Returns
///
/// The field, or `None` when the label is not a text field's.
#[must_use]
pub fn field_for_label(label: &str) -> Option<LoopSetupField> {
    TEXT_FIELDS
        .iter()
        .find(|(name, _)| *name == label)
        .map(|(_, field)| *field)
}

/// Draw the `/loop` setup dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `loop_setup` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let palette = palette_for(app, ctx);
    let Some(state) = app.loop_setup.as_mut() else {
        return false;
    };
    let mut click: Option<Click> = None;
    // The text field the editor in this frame has the focus, if any; the
    // App's `active_field` follows it below.
    let mut focused_field: Option<LoopSetupField> = None;
    material_modal(
        ctx,
        &palette,
        "codemason_loop_dialog",
        LOOP_TITLE,
        WIDTH,
        |ui| {
            material_hint(ui, &palette, "Start a goal-driven loop");
            ui.add_space(space::SM);
            // The agent picker: a Material list, capped so a long agent
            // roster scrolls instead of pushing the form off the dialog.
            let height = AGENT_LIST_HEIGHT.min(body_height(ctx, 0.3, DIALOG_CHROME));
            let list = egui::ScrollArea::vertical()
                .id_salt("codemason_loop_agents")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, (name, description)) in state.agents.iter().enumerate() {
                            let hint = if description.is_empty() {
                                None
                            } else {
                                Some(description.as_str())
                            };
                            if list_item(ui, &palette, name, hint, None, i == state.selected_agent)
                                .clicked()
                            {
                                click = Some(Click::Agent(i));
                            }
                        }
                    })
                    .response
                });
            list.inner
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::List, true, AGENTS_LABEL));
            ui.add_space(space::LG);
            // The form: the goal on its own line, the rest two to a row, so
            // all seven fields and the actions fit a normal window.
            let (goal_label, goal_field) = TEXT_FIELDS[0];
            let goal = state
                .field_mut(goal_field)
                .map(|field| outlined_bound_field(ui, &palette, goal_label, field, None, false, 0));
            if goal
                .as_ref()
                .is_some_and(|response| focus_led_by(response, state.active_field == goal_field))
            {
                focused_field = Some(goal_field);
            }
            ui.add_space(space::MD);
            for pair in TEXT_FIELDS[1..].chunks(2) {
                // Only one editor can gain the keyboard in a frame, so the row
                // carries at most one field to report.
                let mut gained = None;
                ui.columns(2, |columns| {
                    for (column, (label, field)) in columns.iter_mut().zip(pair) {
                        let response = state.field_mut(*field).map(|field| {
                            outlined_bound_field(column, &palette, label, field, None, false, 0)
                        });
                        // Every field is asked, because `focus_led_by` also
                        // surrenders a keyboard the App has moved away from;
                        // only the first that gained it is the row's report.
                        let led = response.is_some_and(|response| {
                            focus_led_by(&response, state.active_field == *field)
                        });
                        if led && gained.is_none() {
                            gained = Some(*field);
                        }
                    }
                });
                if let Some(field) = gained {
                    focused_field = Some(field);
                }
                ui.add_space(space::MD);
            }
            let checkpoints_active = state.active_field == LoopSetupField::Checkpoints;
            if ui
                .horizontal(|ui| {
                    chip(
                        ui,
                        &palette,
                        ChipKind::Filter {
                            selected: state.checkpoints,
                        },
                        None,
                        CHECKPOINTS_LABEL,
                    )
                })
                .inner
                .clicked()
            {
                click = Some(Click::Checkpoints);
            }
            if checkpoints_active {
                // The active row is the chip's, whose own state carries the
                // focus mark; the hint says what Space does.
                material_hint(ui, &palette, "Space toggles the checkpoints");
            }
            if let Some(error) = state.error.as_deref() {
                ui.add_space(space::SM);
                ui.label(
                    egui::RichText::new(format!("error: {error}"))
                        .size(text_size::BODY)
                        .color(rgb(palette.m3.error)),
                );
            }
            ui.add_space(space::LG);
            material_actions(
                ui,
                &palette,
                &[(START, plain(Key::Enter)), (CANCEL, plain(Key::Esc))],
                true,
            );
            ui.add_space(space::MD);
            material_hint(
                ui,
                &palette,
                "Tab next field - Up/Down navigate - Enter start - Esc cancel",
            );
        },
    );
    // The editor that has the focus owns which field is active, so the App's
    // own Up/Down and Space still act on the field being typed into.
    if let Some(field) = focused_field
        && let Some(state) = app.loop_setup.as_mut()
    {
        state.active_field = field;
    }
    match click {
        Some(Click::Agent(i)) => {
            if let Some(state) = app.loop_setup.as_mut() {
                state.selected_agent = i;
            }
        }
        Some(Click::Checkpoints) => {
            if let Some(state) = app.loop_setup.as_mut() {
                state.active_field = LoopSetupField::Checkpoints;
            }
            send_key(ctx, plain(Key::Char(' ')));
        }
        None => {}
    }
    true
}

//! The keyboard of the workflow editor: who has it, and the keys that act on
//! the document.
//!
//! While a control of the pane has the focus, nothing that is typed or pasted
//! reaches the chat's prompt ([`keyboard_owner::register_all_keys`]). The pane
//! also keeps the keyboard when nothing in it has the focus any more: after a
//! press on a button, the canvas or an empty part, and when the focused control
//! was disabled or is gone. Its [`home`] takes the focus then.
//!
//! The pane gives the keyboard up when a person presses something elsewhere,
//! leaves with Tab, or presses Escape at the home.

use codemason_app_core::app::App;
use egui::{Event, Id, Key, Modifiers, Response};

use super::super::{keyboard_owner, workflow_canvas};
use super::{CANVAS, Command};

/// How far a key moves the selected card, in the points of the graph.
const NUDGE: f64 = 20.0;

/// The control of the pane that has the keyboard, or had it last.
#[derive(Debug, Clone, Copy)]
struct Owner {
    control: Id,
    /// The frame in which the pane was last drawn. The person has left a pane
    /// that is not drawn, so it does not claim the keyboard when it is back.
    frame: u64,
    /// Whether something in front of the pane took the keys then.
    is_covered: bool,
}

/// The egui memory slot of the [`Owner`].
fn owner_slot() -> Id {
    Id::unique("codemason_workflow_editor_keyboard")
}

/// The egui memory slot of what the keys of this frame ask for.
fn commands_slot() -> Id {
    Id::unique("codemason_workflow_editor_commands")
}

/// The id of the step list, the home of an open workflow.
pub(super) fn list_id() -> Id {
    Id::unique("codemason_workflow_editor_steps")
}

/// The id of the field with the name of a new workflow, the home of the start
/// screen.
pub(super) fn name_id() -> Id {
    Id::unique("codemason_workflow_editor_name")
}

/// The id of the whole pane, the home while nothing in it can be used.
pub(super) fn pane_id() -> Id {
    Id::unique("codemason_workflow_editor_pane")
}

/// What takes the focus when the pane has the keyboard, but no control has.
pub(super) fn home(app: &App) -> Id {
    if app.workflow_editor_blocked() {
        pane_id()
    } else if app.workflow_editor.document.is_some() {
        list_id()
    } else if app.workflow_editor_busy() {
        pane_id()
    } else {
        name_id()
    }
}

/// Let `control` have the keyboard to itself while it has the focus, and bring
/// it into view when it gets the focus: Tab also reaches what is scrolled away.
pub(super) fn takes_keyboard(ui: &egui::Ui, control: &Response) {
    if control.enabled() {
        keyboard_owner::register_all_keys(ui.ctx(), control.id);
    }
    if control.gained_focus() {
        control.scroll_to_me(None);
    }
}

/// Keep the keyboard in the pane, or give it up. Call it when the pane is drawn.
///
/// `home` was drawn in this frame, in `ui`, which fills the pane.
pub(super) fn keep(ui: &egui::Ui, app: &App, home: Id) {
    let ctx = ui.ctx();
    let frame = ctx.cumulative_frame_nr();
    let slot = owner_slot();
    let last = ctx
        .data(|d| d.get_temp::<Owner>(slot))
        .filter(|owner| owner.frame + 1 >= frame);
    let owner = last.map(|owner| owner.control);
    let focused = ctx.memory(|m| m.focused());
    let is_covered = is_covered(ctx, app);
    // A dialog that has just closed can still have the focus.
    let is_elsewhere = focused != owner && !last.is_some_and(|owner| owner.is_covered);
    let next = if is_covered {
        // A dialog has the keyboard for as long as it is open.
        owner
    } else if keyboard_owner::holds_all_keys(ctx) {
        focused
    } else if let Some(at) = pressed_at(ctx) {
        let is_inside = ui.clip_rect().contains(at) && ctx.layer_id_at(at) == Some(ui.layer_id());
        is_inside.then_some(home)
    } else if focused.is_some() && is_elsewhere {
        None
    } else {
        // Nothing has it, or a control that was disabled or is gone.
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        if pressed(Key::Tab) {
            // The next control gets the focus in the next frame.
            owner
        } else if pressed(Key::Escape) && owner == Some(home) {
            None
        } else {
            owner.map(|_| home)
        }
    };
    let Some(control) = next else {
        ctx.data_mut(|d| d.remove::<Owner>(slot));
        return;
    };
    if control == home && focused != next && !is_covered {
        ctx.memory_mut(|m| m.request_focus(home));
        ctx.request_repaint();
    }
    let owner = Owner {
        control,
        frame,
        is_covered,
    };
    ctx.data_mut(|d| d.insert_temp(slot, owner));
}

/// Where a button of the mouse was pressed in this frame.
fn pressed_at(ctx: &egui::Context) -> Option<egui::Pos2> {
    ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos())?)
}

/// Whether something in front of the pane takes the keys.
fn is_covered(ctx: &egui::Context, app: &App) -> bool {
    crate::dialogs::locks_prompt(app)
        || crate::dialogs::overlay_open(ctx)
        || ctx.memory(|m| m.top_modal_layer().is_some())
        || (app.sidebar.focused && app.sidebar.visible)
}

/// Take the editor's own keys out of the frame's input while the editor has the
/// keyboard, so that no text field, nor the prompt or the App, gets them.
///
/// They act once the pane is drawn: what was typed before them in the same
/// frame is then part of the document. Call it before the keys are routed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App with the editor.
pub fn take_pane_keys(ctx: &egui::Context, app: &App) {
    // The pane may not have been drawn since.
    ctx.data_mut(|d| d.remove::<Vec<Command>>(commands_slot()));
    if !keyboard_owner::holds_all_keys(ctx) || is_covered(ctx, app) {
        return;
    }
    let focused = ctx.memory(|m| m.focused());
    let on_step = focused == Some(list_id())
        || (focused.is_some() && focused == workflow_canvas::focused_card(ctx, CANVAS));
    let mut commands = Vec::new();
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let command = document_key(*key, *modifiers)
                .or_else(|| on_step.then(|| step_key(*key, *modifiers)).flatten());
            let is_taken = command.is_some();
            // A held key saves once.
            commands.extend(command.filter(|c| !(*repeat && *c == Command::Save)));
            !is_taken
        });
    });
    if !commands.is_empty() && !app.workflow_editor_blocked() {
        ctx.data_mut(|d| d.insert_temp(commands_slot(), commands));
    }
}

/// What the keys of this frame ask for, in their order.
pub(super) fn pressed_commands(ctx: &egui::Context) -> Vec<Command> {
    ctx.data_mut(|d| d.remove_temp(commands_slot()))
        .unwrap_or_default()
}

/// What a key does anywhere in the pane.
fn document_key(key: Key, modifiers: Modifiers) -> Option<Command> {
    if !modifiers.command || modifiers.alt {
        return None;
    }
    match (key, modifiers.shift) {
        (Key::Z, false) => Some(Command::Undo),
        (Key::Z, true) | (Key::Y, false) => Some(Command::Redo),
        (Key::S, false) => Some(Command::Save),
        _ => None,
    }
}

/// What a key does to the selection while the step list or a card has the focus.
fn step_key(key: Key, modifiers: Modifiers) -> Option<Command> {
    if modifiers.is_none() {
        return matches!(key, Key::Delete | Key::Backspace).then_some(Command::Delete);
    }
    if !modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.shift {
        return None;
    }
    match key {
        Key::ArrowLeft => Some(Command::Nudge([-NUDGE, 0.0])),
        Key::ArrowRight => Some(Command::Nudge([NUDGE, 0.0])),
        Key::ArrowUp => Some(Command::Nudge([0.0, -NUDGE])),
        Key::ArrowDown => Some(Command::Nudge([0.0, NUDGE])),
        _ => None,
    }
}

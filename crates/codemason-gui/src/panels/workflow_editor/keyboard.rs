//! The keyboard of the workflow editor: who has it, and the keys that act on
//! the document.
//!
//! While a control of the pane has the focus, nothing that is typed or pasted
//! reaches the chat's prompt ([`keyboard_owner::register_all_keys`]). The pane
//! also keeps the keyboard when nothing in it has the focus any more: after a
//! press on a button, the canvas or an empty part, and when the focused control
//! was disabled or is gone. Its [`home`] takes the focus then.
//!
//! The pane has the keyboard only after a person put it there, and gives it up
//! as soon as they press something elsewhere, go to the sessions sidebar, leave
//! with Tab, or press Escape at the home. A dialog in front of the pane gives
//! the keyboard back, unless what was done in it leads to the prompt.

use codemason_app_core::app::App;
use egui::{Event, Id, Key, Modifiers, Response};

use super::super::prompt::prompt_id;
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
    /// While something in front of the pane takes the keys: the state of the
    /// prompt ([`prompt_state`]) when that began.
    covered: Option<Id>,
}

/// The egui memory slot of the [`Owner`].
fn owner_slot() -> Id {
    Id::unique("codemason_workflow_editor_keyboard")
}

/// The egui memory slot of what the keys of this frame ask for.
fn commands_slot() -> Id {
    Id::unique("codemason_workflow_editor_commands")
}

/// The egui memory slot of the input that waits for the next frame.
fn waiting_slot() -> Id {
    Id::unique("codemason_workflow_editor_waiting_input")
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
    let was_covered = last.and_then(|owner| owner.covered);
    let focused = ctx.memory(|m| m.focused());
    let is_covered = is_covered(ctx, app);
    let pressed = pressed_at(ctx).filter(|_| !is_covered);
    let is_inside = |at| ui.clip_rect().contains(at) && ctx.layer_id_at(at) == Some(ui.layer_id());
    let next = if in_sidebar(app) || pressed.is_some_and(|at| !is_inside(at)) {
        // egui takes the focus away only when the button is released.
        if let Some(control) = focused.filter(|_| keyboard_owner::holds_all_keys(ctx)) {
            ctx.memory_mut(|m| m.surrender_focus(control));
        }
        None
    } else if is_covered {
        // A dialog has the keyboard for as long as it is open.
        owner
    } else if was_covered
        .is_some_and(|before| before != prompt_state(app) || focused == Some(prompt_id()))
    {
        None
    } else if keyboard_owner::holds_all_keys(ctx) {
        focused
    } else if pressed.is_some() {
        Some(home)
    } else if focused.is_some() && focused != owner && was_covered.is_none() {
        // A dialog that has just closed can still have the focus.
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
        covered: is_covered.then(|| was_covered.unwrap_or_else(|| prompt_state(app))),
    };
    ctx.data_mut(|d| d.insert_temp(slot, owner));
}

/// Whether the editor had the keyboard when a dialog opened in front of it, and
/// decides who gets it once that is closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub fn waits_for_keyboard(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Owner>(owner_slot()))
        .is_some_and(|owner| owner.covered.is_some() && owner.frame + 1 >= frame)
}

/// What changes when something is put in the prompt, or another one is shown.
fn prompt_state(app: &App) -> Id {
    let session = &app.session;
    Id::unique((
        &session.session_id,
        &session.input,
        session.pending_attachments.len(),
    ))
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
}

/// Whether the person has gone to the sessions sidebar, which takes every key.
const fn in_sidebar(app: &App) -> bool {
    app.sidebar.focused && app.sidebar.visible
}

/// Take the editor's own keys out of the frame's input while the editor has the
/// keyboard, so that no text field, nor the prompt or the App, gets them.
///
/// They act once the pane is drawn: what was typed before them in the same
/// frame is then part of the document. Keys of one frame that act on each other
/// (Down, and then Delete) are spread over the next frames, so that all of them
/// act in the order in which they were pressed. Call it before the keys are
/// routed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App with the editor.
pub fn take_pane_keys(ctx: &egui::Context, app: &App) {
    // The pane may not have been drawn since.
    ctx.data_mut(|d| d.remove::<Vec<Command>>(commands_slot()));
    if let Some(waiting) = ctx.data_mut(|d| d.remove_temp::<Vec<Event>>(waiting_slot())) {
        ctx.input_mut(|input| drop(input.events.splice(0..0, waiting)));
    }
    if !keyboard_owner::holds_all_keys(ctx) || is_covered(ctx, app) || in_sidebar(app) {
        return;
    }
    let focused = ctx.memory(|m| m.focused());
    let on_list = focused == Some(list_id());
    let on_step =
        on_list || (focused.is_some() && focused == workflow_canvas::focused_card(ctx, CANVAS));
    // The start screen has nothing to undo but what is typed in its field.
    let has_document = app.workflow_editor.document.is_some();
    let command_of = |event: &Event| {
        let Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        document_key(*key, *modifiers)
            .filter(|_| has_document)
            .or_else(|| {
                on_step
                    .then(|| step_key(*key, *modifiers, *repeat))
                    .flatten()
            })
            .map(|command| (command, *repeat))
    };

    let mut commands = Vec::new();
    let mut waiting = Vec::new();
    let mut is_after_command = false;
    let mut is_after_other = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            if !is_input(event) {
                return true;
            }
            let command = command_of(event);
            let is_other = command.is_none();
            let must_wait = if is_other {
                is_after_command && !moves_focus(event, on_list)
            } else {
                is_after_other
            };
            if must_wait || !waiting.is_empty() {
                waiting.push(event.clone());
                return false;
            }
            is_after_other |= is_other;
            is_after_command |= !is_other;
            // A held key saves once.
            commands.extend(
                command
                    .filter(|(command, repeat)| !(*repeat && *command == Command::Save))
                    .map(|(command, _)| command),
            );
            is_other
        });
    });
    if !waiting.is_empty() {
        ctx.data_mut(|d| d.insert_temp(waiting_slot(), waiting));
        ctx.request_repaint();
    }
    if !commands.is_empty() && !app.workflow_editor_blocked() {
        ctx.data_mut(|d| d.insert_temp(commands_slot(), commands));
    }
}

/// Whether an event is something that a person pressed, typed or pasted.
const fn is_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::PasteImage(_)
            | Event::PointerButton { .. }
    )
}

/// Whether egui has acted on an event when the frame began. Such an event must
/// stay in its frame.
fn moves_focus(event: &Event, on_list: bool) -> bool {
    match event {
        Event::PointerButton { .. } => true,
        Event::Key { key, .. } => {
            let is_arrow = matches!(
                key,
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
            );
            // The list keeps the arrows for itself.
            *key == Key::Tab || (is_arrow && !on_list)
        }
        _ => false,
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
fn step_key(key: Key, modifiers: Modifiers, is_repeat: bool) -> Option<Command> {
    if modifiers.is_none() {
        return matches!(key, Key::Delete | Key::Backspace).then_some(Command::Delete);
    }
    if !modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.shift {
        return None;
    }
    let by = match key {
        Key::ArrowLeft => [-NUDGE, 0.0],
        Key::ArrowRight => [NUDGE, 0.0],
        Key::ArrowUp => [0.0, -NUDGE],
        Key::ArrowDown => [0.0, NUDGE],
        _ => return None,
    };
    Some(Command::Nudge { by, is_repeat })
}

//! The keys of the workflow editor that act on the document.
//!
//! They act only while the editor has the keyboard, which
//! [`crate::panels::workflow_tab::keyboard`] decides.

// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub) because the module is not public, so keep pub(crate)
// and silence the opposing lint.
#![allow(clippy::redundant_pub_crate)]

use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::WorkflowSide;
use egui::{Event, Id, Key, Modifiers};

use super::super::keyboard_owner;
use super::super::workflow::StepList;
use super::super::workflow_canvas::{self, CardFocus};
use super::super::workflow_tab::keyboard::{Home, in_sidebar, is_covered, is_input, pane_id};
use super::{CANVAS, Command, dry_run, proposal};
use crate::workflow_slot::workflow_slot;

/// How far a key moves the selected card, in the points of the graph.
const NUDGE: f64 = 20.0;

/// The input that waits for the next frame, behind keys that act before it.
#[derive(Debug, Clone, Default)]
struct Waiting {
    events: Vec<Event>,
    /// How many of them came before the last press of a mouse button, with that
    /// press, if there was one.
    after_press: Option<usize>,
}

impl Waiting {
    /// What is left of it in the next frame. When the editor has lost the
    /// keyboard, the keys that were meant for it are dropped.
    ///
    /// `is_covered` is whether something in front of the pane takes the keys.
    fn events_for(mut self, has_keyboard: bool, is_covered: bool) -> Vec<Event> {
        if has_keyboard {
            return self.events;
        }
        match self.after_press {
            // The press has led elsewhere, and what follows it is for there.
            Some(count) => self.events.split_off(count),
            // A key has opened the dialog, and only what followed it waits.
            None if is_covered => self.events,
            None => Vec::new(),
        }
    }
}

/// The egui memory slot of what the keys of this frame ask for.
fn commands_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_editor_commands"))
}

/// The egui memory slot of the input that waits for the next frame. One window
/// shows the workflow at a time. When the workflow goes to another one, the shell
/// calls [`drop_waiting_input`], so that this never reaches another keyboard.
fn waiting_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_editor_waiting_input"))
}

/// Whether input waits for the next [`take_pane_keys`].
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub(crate) fn has_waiting_input(ctx: &egui::Context) -> bool {
    let slot = waiting_slot(ctx);
    ctx.data(|d| d.get_temp::<Waiting>(slot)).is_some()
}

/// Forget the input that waits for the next [`take_pane_keys`].
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(crate) fn drop_waiting_input(ctx: &egui::Context) {
    let slot = waiting_slot(ctx);
    ctx.data_mut(|d| d.remove::<Waiting>(slot));
}

/// Forget what the keys of the noted workflow have left, which is closed.
pub(super) fn forget(ctx: &egui::Context) {
    drop_waiting_input(ctx);
    let (commands, list, name) = (commands_slot(ctx), list_id(ctx), name_id(ctx));
    ctx.data_mut(|d| {
        d.remove::<Vec<Command>>(commands);
        d.remove::<String>(name);
    });
    StepList::forget(ctx, list);
}

/// The id of the step list, the home of an open workflow. In a dry run the list of
/// its path has this id.
pub(super) fn list_id(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_editor_steps"))
}

/// The id of the field with the name of a new workflow, the home of the start
/// screen.
pub(super) fn name_id(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_editor_name"))
}

/// What takes the focus when the editor has the keyboard, but no control has.
pub(super) fn home(ctx: &egui::Context, app: &App) -> Home {
    let is_blocked = app.workflow_editor_blocked();
    let has_document = app.workflow_editor.document.is_some();
    let is_ready = is_blocked || has_document || !app.workflow_editor_reading();
    let control = if is_blocked || !is_ready {
        pane_id()
    } else if has_document {
        list_id(ctx)
    } else {
        name_id(ctx)
    };
    Home { control, is_ready }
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
pub(crate) fn take_pane_keys(ctx: &egui::Context, app: &App) {
    let (commands_slot, waiting_slot) = (commands_slot(ctx), waiting_slot(ctx));
    // The pane may not have been drawn since.
    ctx.data_mut(|d| d.remove::<Vec<Command>>(commands_slot));
    let is_covered = is_covered(ctx, app);
    let has_keyboard = app.workflow_side == WorkflowSide::Edit
        && keyboard_owner::holds_all_keys(ctx)
        && !is_covered
        && !in_sidebar(app);
    if let Some(waiting) = ctx.data_mut(|d| d.remove_temp::<Waiting>(waiting_slot)) {
        let events = waiting.events_for(has_keyboard, is_covered);
        ctx.input_mut(|input| drop(input.events.splice(0..0, events)));
    }
    let Some(focused) = ctx.memory(|m| m.focused()).filter(|_| has_keyboard) else {
        return;
    };
    let document = app.workflow_editor.document.as_ref();
    let is_dry_run = document.is_some_and(|it| it.dry_run().is_some());
    let proposal = document.and_then(|it| it.proposal());
    // Its cards are only looked at, and the selected step is another one.
    let is_result = !is_dry_run && proposal.is_some_and(|view| view.shows_result());
    let canvas = if is_dry_run {
        dry_run::CANVAS
    } else if is_result {
        proposal::CANVAS
    } else {
        CANVAS
    };
    let card = workflow_canvas::card_focus(ctx, canvas, focused);
    let on_card = card != CardFocus::NoCard;
    let on_step = on_card || focused == list_id(ctx);
    // The start screen has nothing to undo but what is typed in its field.
    let has_document = document.is_some();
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
                (on_step && !(on_card && is_result))
                    .then(|| step_key(*key, *modifiers, *repeat))
                    .flatten()
            })
            .map(|command| (command, *repeat))
    };

    let mut commands = Vec::new();
    let mut waiting = Waiting::default();
    let mut is_after_command = false;
    let mut is_after_other = false;
    let mut is_after_tab = false;
    let mut is_after_arrow = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            if !is_input(event) {
                return true;
            }
            let command = command_of(event);
            let is_other = command.is_none();
            let must_wait = if is_other {
                (is_after_command && !moves_focus(event, on_step))
                    // Tab leaves the list or the card when that is drawn.
                    || (is_after_tab && on_step && is_arrow(event))
                    // egui moves the focus on only from where it was before. The
                    // canvas passes a Tab on that comes later.
                    || (is_after_arrow && on_card && is_tab(event))
            } else {
                // The card is not selected before it is drawn.
                is_after_other || (on_step && card == CardFocus::New)
            };
            let must_wait = must_wait || !waiting.events.is_empty();
            if must_wait {
                waiting.events.push(event.clone());
            }
            if matches!(event, Event::PointerButton { pressed: true, .. }) {
                waiting.after_press = Some(waiting.events.len());
            }
            if must_wait {
                return false;
            }
            is_after_tab |= is_tab(event);
            is_after_arrow |= is_arrow(event);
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
    if !waiting.events.is_empty() {
        ctx.data_mut(|d| d.insert_temp(waiting_slot, waiting));
        ctx.request_repaint();
    }
    // In a dry run the keys are taken as well, and do nothing.
    if !commands.is_empty() && !is_dry_run && !app.workflow_editor_blocked() {
        ctx.data_mut(|d| d.insert_temp(commands_slot, commands));
    }
}

/// Whether egui has acted on an event when the frame began. Such an event must
/// stay in its frame. The step list and the cards act on the arrows themselves.
fn moves_focus(event: &Event, on_step: bool) -> bool {
    matches!(event, Event::PointerButton { .. }) || is_tab(event) || (!on_step && is_arrow(event))
}

/// Whether an event is the Tab key, also with Shift.
const fn is_tab(event: &Event) -> bool {
    matches!(event, Event::Key { key: Key::Tab, .. })
}

/// Whether an event is an arrow key.
const fn is_arrow(event: &Event) -> bool {
    matches!(
        event,
        Event::Key {
            key: Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight,
            ..
        }
    )
}

/// What the keys of this frame ask for, in their order.
pub(super) fn pressed_commands(ctx: &egui::Context) -> Vec<Command> {
    let slot = commands_slot(ctx);
    ctx.data_mut(|d| d.remove_temp(slot)).unwrap_or_default()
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

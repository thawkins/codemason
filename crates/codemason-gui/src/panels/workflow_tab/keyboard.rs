//! Who has the keyboard while the Workflow tab is in front.
//!
//! While a control of the tab has the focus, nothing that is typed or pasted
//! reaches the chat's prompt (`keyboard_owner::register_all_keys`). The tab
//! also keeps the keyboard when nothing in it has the focus any more: after a
//! press on a button, the canvas or an empty part, and when the focused control
//! was disabled or is gone. The home of the side that is shown takes the focus
//! then (`Home`).
//!
//! The tab has the keyboard only after a person put it there: with a press in
//! it, with Tab, by going to it ([`take`]), or with a command that opens
//! something in it ([`request`]). It gives the keyboard up as soon as they press
//! something elsewhere, go to the sessions sidebar or the transcript
//! ([`give_up`]), leave with Tab, or press Escape at the home. A dialog in front
//! of the tab gives the keyboard back, unless what was done in it leads to the
//! prompt.
//!
//! When something that the person did not do just now covers the tab, what they
//! go on typing is dropped ([`hold`]) until they choose where to go.
//!
//! Each window has a keyboard focus of its own, so every function acts on the
//! window whose pass is running. The tab can be in a window
//! of its own: call [`request`] and [`take`] in the pass of the window that shows
//! it, and [`give_up`] in that of the main window, which has the prompt.
//!
//! Dependencies: `egui`, `codemason-app-core` for the prompt and the sidebar,
//! and the record of [`keyboard_owner`].

use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state;
use egui::{Event, Id, Key, Response, ViewportId};

use super::super::keyboard_owner;
use super::super::prompt::prompt_id;
use crate::keys::to_key_input;
use crate::metrics::space;
use crate::panel_windows::frame_nr;

/// What takes the focus when the tab has the keyboard, but no control has.
#[derive(Debug, Clone, Copy)]
pub(in crate::panels) struct Home {
    /// A control that was drawn in this frame.
    pub control: Id,
    /// Whether what a command asked for can be used: nothing is being read.
    pub is_ready: bool,
}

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

/// The egui memory slot of the [`Owner`]. Each window has a slot of its own, as
/// for the other two, because it has its own focus.
fn owner_slot(window: ViewportId) -> Id {
    Id::unique(("codemason_workflow_tab_keyboard", window))
}

/// A person has asked for the pane, which gets the keyboard once it can be used,
/// unless they go on elsewhere before that.
#[derive(Debug, Clone, Copy)]
struct Request {
    /// The frame in which it was made.
    made: u64,
    /// The last frame in which it was looked at. It ends with the pane.
    frame: u64,
    /// The state of the prompt ([`prompt_state`]) when it was made.
    prompt: Id,
    /// What had the focus then.
    focused: Option<Id>,
    /// Whether something in front of the pane took the keys in the last frame.
    was_covered: bool,
    /// Whether the tab gets the keyboard in any case, also while something is
    /// read: the person went to the tab itself.
    at_once: bool,
}

/// The egui memory slot of the [`Request`].
fn request_slot(window: ViewportId) -> Id {
    Id::unique(("codemason_workflow_tab_request", window))
}

/// What is typed goes nowhere, because the tab was covered while the person typed
/// in it.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// The state of the prompt ([`prompt_state`]) when that began.
    prompt: Id,
    /// Whether [`held_id`] has the focus. It gets it once no dialog is open.
    has_focus: bool,
}

/// The egui memory slot of [`Held`].
fn held_slot(window: ViewportId) -> Id {
    Id::unique(("codemason_workflow_tab_held", window))
}

/// Forget who has the keyboard in `window`, which is closed for good.
pub(super) fn forget_window(ctx: &egui::Context, window: ViewportId) {
    ctx.data_mut(|d| {
        d.remove::<Owner>(owner_slot(window));
        d.remove::<Request>(request_slot(window));
        d.remove::<Held>(held_slot(window));
    });
}

/// The id of what has the focus meanwhile.
fn held_id() -> Id {
    Id::unique("codemason_workflow_tab_held_keyboard")
}

/// Said to a screen reader while what is typed goes nowhere.
const HELD: &str = "The transcript is in front. Go to the prompt or back to the workflow.";

/// The id of the whole tab, the home while nothing in it can be used.
pub(in crate::panels) fn pane_id() -> Id {
    Id::unique("codemason_workflow_tab_pane")
}

/// Whether `control` has got the focus in this frame, and not by a press of the
/// mouse on it.
///
/// Only then may it be brought into view. What is pressed is in sight, and its text
/// would move under the pointer, which egui takes for a selection by dragging: the
/// next key would overwrite it. A press elsewhere that leads to `control` counts, as
/// one on a row does for its list.
pub(in crate::panels) fn is_entered(control: &Response) -> bool {
    // There is a position also in the frame of the release, and for a press that is
    // over within one frame.
    control.gained_focus() && control.interact_pointer_pos().is_none()
}

/// Let `control` have the keyboard to itself while it has the focus, and bring it
/// into view when it [is entered](is_entered): Tab also reaches what is scrolled away.
pub(in crate::panels) fn takes_keyboard(ui: &egui::Ui, control: &Response) {
    if control.enabled() {
        keyboard_owner::register_all_keys(ui.ctx(), control.id);
    }
    if is_entered(control) {
        // With the focus ring and the label on the edge of a field.
        ui.scroll_to_rect(control.rect.expand(space::SM), None);
    }
}

/// Give the tab the keyboard once what it shows can be used, because a person has
/// asked for that, unless they type in the prompt or go elsewhere until then.
///
/// # Arguments
///
/// * `ctx` - the frame's context, in the pass of the window that shows the tab.
/// * `app` - the App with the two sides.
pub fn request(ctx: &egui::Context, app: &mut App) {
    ask(ctx, app, false);
}

/// Give the tab the keyboard when it is drawn next, because a person went to it.
///
/// # Arguments
///
/// * `ctx` - the frame's context, in the pass of the window that shows the tab.
/// * `app` - the App with the two sides.
pub fn take(ctx: &egui::Context, app: &mut App) {
    ask(ctx, app, true);
}

/// Give the keyboard to the prompt, because a person went to the transcript. A tab
/// in a window of its own keeps the keyboard of that window.
///
/// # Arguments
///
/// * `ctx` - the frame's context, in the pass of the main window.
/// * `app` - the App with the prompt.
pub fn give_up(ctx: &egui::Context, app: &mut App) {
    if in_sidebar(app) {
        sessions_sidebar_state::unfocus(app);
    }
    let (owner, request, held) = (
        owner_slot(ctx.viewport_id()),
        request_slot(ctx.viewport_id()),
        held_slot(ctx.viewport_id()),
    );
    ctx.data_mut(|d| {
        d.remove::<Owner>(owner);
        d.remove::<Request>(request);
        d.remove::<Held>(held);
    });
    let prompt = prompt_id(ctx);
    ctx.memory_mut(|m| m.request_focus(prompt));
}

/// The transcript has come to the front some time after the person asked for it.
/// Give the keyboard to the prompt, as [`give_up`], unless they type in the tab by
/// now. If the tab `is_covered` by the transcript, that is held back from then on.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App with the prompt.
/// * `is_covered` - whether the tab can no longer be seen.
pub fn give_up_unless_typing(ctx: &egui::Context, app: &mut App, is_covered: bool) {
    let slot = held_slot(ctx.viewport_id());
    let is_held = ctx.data(|d| d.get_temp::<Held>(slot)).is_some();
    if !is_held && last_owner(ctx).is_none() {
        give_up(ctx, app);
    } else if is_covered {
        let held = Held {
            prompt: prompt_state(app),
            has_focus: false,
        };
        ctx.data_mut(|d| d.insert_temp(slot, held));
    }
}

/// Keep what is typed from the prompt after [`give_up_unless_typing`], until the
/// person presses something, leaves with Tab or Escape, or goes to a tab. Call it
/// in every frame, after the tabs are drawn.
///
/// # Arguments
///
/// * `ui` - the ui of the window.
/// * `app` - the App with the prompt.
pub fn hold(ui: &egui::Ui, app: &App) {
    let ctx = ui.ctx();
    let slot = held_slot(ctx.viewport_id());
    let Some(mut held) = ctx.data(|d| d.get_temp::<Held>(slot)) else {
        return;
    };
    let id = held_id();
    let focused = ctx.memory(|m| m.focused());
    let is_covered = is_covered(ctx, app);
    let has_left = if is_covered {
        false
    } else if held.has_focus {
        focused != Some(id)
    } else {
        // What was done in a dialog leads to the prompt.
        focused == Some(prompt_id(ctx)) || held.prompt != prompt_state(app)
    };
    if has_left || in_sidebar(app) || (!is_covered && pressed_at(ctx).is_some()) {
        ctx.data_mut(|d| d.remove::<Held>(slot));
        ctx.memory_mut(|m| m.surrender_focus(id));
        return;
    }
    if !is_covered && !held.has_focus {
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }
    held.has_focus = !is_covered;
    ctx.data_mut(|d| d.insert_temp(slot, held));
    if held.has_focus {
        let place = egui::Rect::from_min_size(ui.max_rect().min, egui::Vec2::ZERO);
        let holder = ui.interact(place, id, egui::Sense::focusable_noninteractive());
        holder.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, HELD));
        keyboard_owner::register_all_keys(ctx, id);
    }
}

/// The [`Owner`], if the tab was drawn in this frame or in the last one.
fn last_owner(ctx: &egui::Context) -> Option<Owner> {
    let frame = frame_nr(ctx);
    let slot = owner_slot(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Owner>(slot))
        .filter(|owner| owner.frame + 1 >= frame)
}

/// Leave a [`Request`].
fn ask(ctx: &egui::Context, app: &mut App, at_once: bool) {
    if in_sidebar(app) {
        // The command was given from there, and is what they did last.
        sessions_sidebar_state::unfocus(app);
    }
    let frame = frame_nr(ctx);
    let request = Request {
        made: frame,
        frame,
        prompt: prompt_state(app),
        focused: ctx.memory(|m| m.focused()),
        was_covered: is_covered(ctx, app),
        at_once,
    };
    let (slot, held) = (
        request_slot(ctx.viewport_id()),
        held_slot(ctx.viewport_id()),
    );
    ctx.data_mut(|d| {
        d.insert_temp(slot, request);
        d.remove::<Held>(held);
    });
}

/// The [`Request`] that is still open.
fn open_request(ctx: &egui::Context) -> Option<Request> {
    let frame = frame_nr(ctx);
    let slot = request_slot(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Request>(slot))
        .filter(|request| request.frame + 1 >= frame)
}

/// Look after the open [`Request`]. `is_covered` is as in [`Request`], and
/// `is_elsewhere` is whether the person has gone elsewhere in this frame.
///
/// # Returns
///
/// Whether the pane gets the keyboard now.
fn take_request(
    ctx: &egui::Context,
    app: &App,
    is_ready: bool,
    is_covered: bool,
    is_elsewhere: bool,
) -> bool {
    let Some(mut request) = open_request(ctx) else {
        return false;
    };
    let slot = request_slot(ctx.viewport_id());
    ctx.data_mut(|d| d.remove::<Request>(slot));
    let frame = frame_nr(ctx);
    if request.at_once {
        // The palette that it was chosen in still covers the tab for a frame.
        if is_covered && !is_elsewhere {
            request.frame = frame;
            ctx.data_mut(|d| d.insert_temp(slot, request));
            ctx.request_repaint();
        }
        return !is_elsewhere && !is_covered;
    }
    let focused = ctx.memory(|m| m.focused());
    // A dialog that has just closed can still have the focus.
    let went_to_control = !(is_covered || request.was_covered)
        && focused.is_some()
        && focused != Some(prompt_id(ctx))
        && focused != request.focused
        && !keyboard_owner::holds_all_keys(ctx);
    // The frame it was made in still has the keys of the command.
    let is_new = request.made == frame;
    if is_elsewhere
        || went_to_control
        || request.prompt != prompt_state(app)
        || !(is_new || is_covered) && goes_on_in_prompt(ctx, app)
    {
        return false;
    }
    if is_ready && !is_covered && !is_new {
        return true;
    }
    request.frame = frame;
    request.was_covered = is_covered;
    ctx.data_mut(|d| d.insert_temp(slot, request));
    // What is read and what is open in front of the pane wake the window
    // themselves; a dialog still takes the focus in the frame after it closed.
    if is_ready && !has_dialog(ctx, app) {
        ctx.request_repaint();
    }
    false
}

/// Whether this frame has input that changes the prompt or moves its caret, or a
/// Tab.
fn goes_on_in_prompt(ctx: &egui::Context, app: &App) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|event| match event {
            Event::Key {
                key: Key::Tab | Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End,
                pressed: true,
                ..
            } => true,
            Event::Key { .. } => to_key_input(event).is_some_and(|key| app.key_edits_prompt(key)),
            Event::PointerButton { .. } | Event::Copy => false,
            _ => is_input(event),
        })
    })
}

/// Keep the keyboard in the pane, or give it up. Call it when the pane is drawn.
///
/// `home` was drawn in this frame, in `ui`, which fills the pane.
pub(in crate::panels) fn keep(ui: &egui::Ui, app: &App, home: Home) {
    let Home {
        control: home,
        is_ready,
    } = home;
    let ctx = ui.ctx();
    let frame = frame_nr(ctx);
    let slot = owner_slot(ctx.viewport_id());
    let last = last_owner(ctx);
    let owner = last.map(|owner| owner.control);
    let was_covered = last.and_then(|owner| owner.covered);
    let focused = ctx.memory(|m| m.focused());
    let is_covered = is_covered(ctx, app);
    let pressed = pressed_at(ctx).filter(|_| !is_covered);
    // A menu that was opened from the pane, such as that of the run picker.
    let in_menu = owner.is_some() && egui::Popup::is_any_open(ctx);
    if in_menu && let Some(focused) = focused {
        keyboard_owner::register_all_keys(ctx, focused);
    }
    let is_inside = |at| {
        ctx.layer_id_at(at).is_some_and(|layer| {
            layer == ui.layer_id() && ui.clip_rect().contains(at)
                || in_menu && layer.order == egui::Order::Foreground
        })
    };
    // The sidebar has the keys of the main window only.
    let is_in_main = ctx.viewport_id() == ViewportId::ROOT;
    let is_elsewhere = is_in_main && in_sidebar(app) || pressed.is_some_and(|at| !is_inside(at));
    let is_requested = take_request(ctx, app, is_ready, is_covered, is_elsewhere);
    let next = if is_elsewhere {
        // egui takes the focus away only when the button is released.
        if let Some(control) = focused.filter(|_| keyboard_owner::holds_all_keys(ctx)) {
            ctx.memory_mut(|m| m.surrender_focus(control));
        }
        None
    } else if is_covered {
        // A dialog has the keyboard for as long as it is open.
        owner
    } else if is_requested && !keyboard_owner::holds_all_keys(ctx) {
        Some(home)
    } else if was_covered
        .is_some_and(|before| before != prompt_state(app) || focused == Some(prompt_id(ctx)))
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

/// Whether the tab had the keyboard when a dialog opened in front of it, and
/// decides who gets it once that is closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
#[must_use]
pub(crate) fn waits_for_keyboard(ctx: &egui::Context) -> bool {
    let slot = held_slot(ctx.viewport_id());
    let is_held = ctx.data(|d| d.get_temp::<Held>(slot)).is_some();
    is_held || last_owner(ctx).is_some_and(|owner| owner.covered.is_some())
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
pub(in crate::panels) fn is_covered(ctx: &egui::Context, app: &App) -> bool {
    has_dialog(ctx, app) || ctx.memory(|m| m.top_modal_layer().is_some())
}

/// Whether a dialog is open in front of the window. All of them are in the main
/// one, and some leave the others alone.
fn has_dialog(ctx: &egui::Context, app: &App) -> bool {
    if ctx.viewport_id() != ViewportId::ROOT {
        return crate::dialogs::blocks_panel_windows(ctx, app);
    }
    crate::dialogs::locks_prompt(app) || crate::dialogs::overlay_open(ctx)
}

/// Whether the person has gone to the sessions sidebar, which takes every key.
pub(in crate::panels) const fn in_sidebar(app: &App) -> bool {
    app.sidebar.focused && app.sidebar.visible
}

/// Whether an event is something that a person pressed, typed or pasted.
pub(crate) const fn is_input(event: &Event) -> bool {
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

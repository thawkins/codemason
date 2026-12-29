//! The card in the transcript about a workflow that an agent handed to the editor: a
//! sentence that says what became of it, and the buttons for what can be done now.
//!
//! | state | buttons |
//! | --- | --- |
//! | a draft that is open, or changes that wait | `Show` |
//! | a draft that waits | `Open in a window`, `Discard` |
//! | any other | none |
//!
//! [`workflow_card_ui`] does nothing itself: it returns what was chosen, and the
//! transcript does it once it is drawn. Nothing here saves, runs, accepts or refuses.
//!
//! The ids of the buttons hold the number of the card, so a press that began on one card
//! does nothing on another that took its place. When a button goes away with the
//! keyboard on it, the sentence gets the keyboard, where no key does anything.
//!
//! The name comes from an agent. It is drawn literally, on one line, with hidden
//! characters written out.
//!
//! Dependencies: `egui`, `codemason-app-core` for the card, and [`crate::material`].

use codemason_app_core::app::{CardState, CardWorkflow, WorkflowCard};
use egui::{CornerRadius, FontId, Id, Label, RichText, Sense, UiBuilder};

use super::keyboard_owner;
use super::workflow_editor::dry_run::key_press;
use super::workflow_editor::proposal::one_line;
use super::workflow_tab::keyboard::is_entered;
use crate::dialogs::is_multiple_click;
use crate::material::button::{ButtonKind, HEIGHT, button};
use crate::material::card::{CardKind, card_frame, padding};
use crate::material::dialog::dialog_actions_wrapped;
use crate::material::feedback::plain_tooltip;
use crate::material::paint_focus_ring;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::written_out::written_out;

/// Brings the draft, or the workflow with the proposal, to the front.
pub const SHOW: &str = "Show";

/// Opens the draft that waits.
pub const OPEN_IN_WINDOW: &str = "Open in a window";

/// Drops the draft that waits.
pub const DISCARD: &str = "Discard";

/// How many characters of a name the sentence shows, so that the buttons stay in sight.
const NAME_LENGTH: usize = 80;

/// The width of the line around a card, in points.
const STROKE: f32 = 1.0;

/// What a person chose on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAction {
    /// Bring what the card is about to the front.
    Show,
    /// Open the draft that waits in a window.
    OpenInWindow,
    /// Drop the draft that waits.
    Discard,
}

/// The buttons of a card, the rightmost first.
const fn buttons(
    state: CardState,
    workflow: CardWorkflow,
) -> &'static [(ButtonKind, &'static str, CardAction)] {
    match state {
        CardState::DraftWaiting => &[
            (ButtonKind::Tonal, OPEN_IN_WINDOW, CardAction::OpenInWindow),
            (ButtonKind::Text, DISCARD, CardAction::Discard),
        ],
        CardState::DraftOpened | CardState::Proposed if workflow.is_open() => {
            &[(ButtonKind::Tonal, SHOW, CardAction::Show)]
        }
        CardState::DraftOpened
        | CardState::Proposed
        | CardState::DraftReplaced
        | CardState::DraftDiscarded
        | CardState::Accepted
        | CardState::Refused
        | CardState::Ended => &[],
    }
}

/// The height that a card is expected to take, before it is drawn.
///
/// # Arguments
///
/// * `state`, `workflow` - as for [`workflow_card_ui`].
/// * `row` - the height of a line of text.
pub(super) fn card_height(state: CardState, workflow: CardWorkflow, row: f32) -> f32 {
    let actions = if buttons(state, workflow).is_empty() {
        0.0
    } else {
        space::SM + HEIGHT
    };
    2.0f32.mul_add(padding() + STROKE, row) + actions
}

/// Draw the card of a workflow that an agent handed over.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `card` - what it is about.
/// * `workflow` - how that is open.
///
/// # Returns
///
/// What a person chose in this frame, for the caller to do after drawing.
pub fn workflow_card_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    card: &WorkflowCard,
    workflow: CardWorkflow,
) -> Option<CardAction> {
    let ctx = ui.ctx().clone();
    // A session is shown in one window only, so its cards need no id for each.
    let id = Id::unique(("codemason_workflow_card", card.number));
    let buttons = buttons(card.state, workflow);
    // The first label tells the rows of buttons apart.
    let row = buttons.first().map(|(_, label, _)| *label);
    let kind = if buttons.is_empty() {
        CardKind::Filled
    } else {
        CardKind::Outlined
    };
    let before: Drawn = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let focused = ctx.memory(|m| m.focused());
    let is_of = |ids: &[Id]| focused.is_some_and(|focused| ids.contains(&focused));
    let keyboard = if row != before.row && is_of(&before.buttons) {
        Keyboard::Comes
    } else if is_of(before.sentence.as_slice()) {
        Keyboard::Stays
    } else {
        Keyboard::Elsewhere
    };
    ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
        let shown = card_frame(kind, palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut drawn = Drawn {
                row,
                sentence: Some(sentence_ui(ui, palette, card, workflow, keyboard)),
                buttons: Vec::new(),
            };
            let chosen = row.and_then(|row| {
                ui.add_space(space::SM);
                // The buttons of another state are other ones, also in the same place.
                let own = UiBuilder::new().scope_id(id.with(row));
                let shown = ui.scope_builder(own, |ui| {
                    buttons_ui(ui, palette, buttons, &mut drawn.buttons)
                });
                shown.inner
            });
            if drawn != before {
                ctx.data_mut(|d| d.insert_temp(id, drawn));
            }
            chosen
        });
        shown.inner
    })
    .inner
}

/// What a card had when it was last drawn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Drawn {
    /// The label of the first button.
    row: Option<&'static str>,
    sentence: Option<Id>,
    buttons: Vec<Id>,
}

/// Whether the sentence has the keyboard. It gets it when the button is gone that had
/// it, and keeps it while it stays there. Otherwise the next key would go to the
/// prompt, which Enter sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keyboard {
    Comes,
    Stays,
    Elsewhere,
}

/// The sentence of `card`. Returns its id.
fn sentence_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    card: &WorkflowCard,
    workflow: CardWorkflow,
    keyboard: Keyboard,
) -> Id {
    let font = FontId::proportional(text_size::BODY);
    let name = written_out(ui.ctx(), &font, &one_line(&card.name));
    let short = match name.char_indices().nth(NAME_LENGTH) {
        Some((end, _)) => format!("{}...", &name[..end]),
        None => name.clone(),
    };
    let text = RichText::new(card.state.sentence(&short, workflow))
        .size(text_size::BODY)
        .color(rgb(palette.m3.on_surface));
    let mut label = Label::new(text);
    if keyboard != Keyboard::Elsewhere {
        label = label.sense(Sense::focusable_noninteractive());
    }
    let mut text = ui.add(label);
    if keyboard == Keyboard::Comes {
        text.request_focus();
    }
    if keyboard != Keyboard::Elsewhere {
        keyboard_owner::register(ui.ctx(), text.id);
        paint_focus_ring(ui, &text, CornerRadius::same(radius::SM), palette);
    }
    if short != name {
        text = plain_tooltip(text, palette, &name);
    }
    text.id
}

/// The row of `buttons`, whose ids go to `drawn`.
fn buttons_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    buttons: &[(ButtonKind, &str, CardAction)],
    drawn: &mut Vec<Id>,
) -> Option<CardAction> {
    // The first click has chosen. A key that is held was pressed for something else, or
    // has chosen as well.
    let is_repeated = is_multiple_click(ui.ctx()) || key_press(ui.ctx()) == Some(true);
    let mut chosen = None;
    dialog_actions_wrapped(ui, |ui| {
        for (kind, label, action) in buttons {
            let response = button(ui, palette, *kind, None, label);
            keyboard_owner::register(ui.ctx(), response.id);
            if is_entered(&response) {
                response.scroll_to_me(None);
            }
            if response.clicked() && !is_repeated {
                chosen = Some(*action);
            }
            drawn.push(response.id);
        }
    });
    chosen
}

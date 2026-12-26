//! The inline plan-review widget: a plan awaiting the reader's decision drawn
//! as a card in the transcript of the session that produced it.
//!
//! This replaces the window modal that used to ask "Approve plan?": the modal
//! covered the transcript the plan belongs to and took every key while it was
//! open, so a reader could neither re-read the code above the plan nor type
//! while deciding.
//!
//! # The card
//!
//! An outlined [`crate::material::card`] holding a kicker line, the plan body
//! and the Material action row. The row is laid out right to left, so the most
//! likely action sits at the right edge:
//!
//! | button | kind | what it does |
//! | --- | --- | --- |
//! | `Implement` | filled | accept, and start implementing at once |
//! | `Implement with a swarm` | tonal | accept, and hand the work to a swarm |
//! | `Approve` | outlined | accept, and start nothing |
//! | `Reject` | text | discard, and have the plan revised |
//!
//! The body is drawn by the caller through `body`, so the transcript's own
//! Markdown renderer draws the plan and this module stays free of it. There is
//! no nested scroll area: the card already sits inside the transcript's, and a
//! second one would swallow the wheel over the plan.
//!
//! # What the widget reports
//!
//! [`pending_ui`] performs no decision: it returns the [`PlanAction`] the
//! reader asked for this frame, and the transcript view publishes it through
//! app-core's single resolution path. A settled plan is drawn by
//! [`settled_ui`] as a one-line record, so the transcript keeps a trace of the
//! decision without repeating the plan text it already holds.
//!
//! # Keys
//!
//! The widget adds no window-wide chord. Its buttons are ordinary egui
//! widgets, so `Tab` and `Shift+Tab` walk them in draw order and `Enter` (or
//! `Space`) activates the focused one. [`holds_keyboard`] reports that one of
//! them held the focus when it last drew, so the prompt keeps those presses in
//! egui's input instead of also forwarding `Tab` (which would cycle agents) or
//! `Enter` (which would send the prompt's draft).
//!
//! Dependencies: `egui`, [`crate::material`], [`crate::metrics`] and
//! [`crate::palette`].

use codemason_app_core::app::PlanDecision;
use egui::{Id, IdSet, RichText};

use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::dialog::dialog_actions_wrapped;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::window_slot::window_slot;

/// The card's kicker line: it tells the reader, and a screen reader, that the
/// plan is waiting on them.
pub const PLAN_WAITING_LABEL: &str = "Plan is awaiting your review";

/// The settled record's kicker line, followed by the decision taken.
pub const PLAN_SETTLED_LABEL: &str = "Plan decided";

/// Accept the plan and start implementing at once.
pub const IMPLEMENT: &str = "Implement";

/// Accept the plan and hand its execution to a swarm.
pub const IMPLEMENT_WITH_SWARM: &str = "Implement with a swarm";

/// Accept the plan and start nothing.
pub const APPROVE: &str = "Approve";

/// Discard the plan and have it revised.
pub const REJECT: &str = "Reject";

/// The four buttons, in the order they are added to the action row (right to
/// left, so the first entry is the rightmost button).
///
/// One table for both the drawing and the tests, so a button's label can never
/// drift from the decision it publishes.
pub const BUTTONS: [(&str, ButtonKind, PlanDecision); 4] = [
    (IMPLEMENT, ButtonKind::Filled, PlanDecision::Implement),
    (
        IMPLEMENT_WITH_SWARM,
        ButtonKind::Tonal,
        PlanDecision::ImplementWithSwarm,
    ),
    (APPROVE, ButtonKind::Outlined, PlanDecision::Approve),
    (REJECT, ButtonKind::Text, PlanDecision::Reject),
];

/// What the reader asked the widget to do this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanAction {
    /// The decision the reader took.
    pub decision: PlanDecision,
}

/// The temporary-memory id of the widget's keyboard-focus record.
///
/// One record for the whole transcript of a window rather than one per plan,
/// because at most one plan is ever pending in a session.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The id [`holds_keyboard`] reads and the renderer writes.
fn focus_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("plan_widget_buttons"))
}

/// The buttons the widget had on the frame that last drew them.
///
/// Recorded per frame and read by [`holds_keyboard`] before the next frame's
/// keys are routed, so a `Tab` press belongs to the button the reader saw
/// focused rather than to whatever egui has already moved on to.
#[derive(Debug, Clone, Default)]
struct ButtonFocus {
    /// The egui frame the record was written in, so a new frame starts a new
    /// record and a plan that stopped being drawn leaves no stop behind.
    frame: u64,
    /// The egui ids of every button the draw registered.
    buttons: IdSet,
}

impl ButtonFocus {
    /// The record for `frame`, or an empty one when the stored record is from
    /// an earlier frame.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context.
    /// * `frame` - the frame being drawn.
    ///
    /// # Returns
    ///
    /// This frame's record, to add this draw's buttons to.
    fn current(ctx: &egui::Context, frame: u64) -> Self {
        let slot = focus_id(ctx);
        ctx.data(|d| d.get_temp::<Self>(slot))
            .filter(|record| record.frame == frame)
            .unwrap_or(Self {
                frame,
                ..Self::default()
            })
    }

    /// Add one button of the widget to the record.
    ///
    /// # Arguments
    ///
    /// * `control` - the egui id of the button.
    fn add(&mut self, control: Id) {
        self.buttons.insert(control);
    }

    /// Whether `control` is one of the widget's buttons on this record.
    ///
    /// # Arguments
    ///
    /// * `control` - the egui id egui reports as focused.
    ///
    /// # Returns
    ///
    /// `true` for a button this module drew.
    fn owns(&self, control: Id) -> bool {
        self.buttons.contains(&control)
    }
}

/// Whether one of the plan widget's buttons held the keyboard focus when it
/// last drew.
///
/// `Tab`, `Shift+Tab`, `Enter` and `Space` belong to a focused button: the
/// first two walk the widget's buttons and the last two activate the focused
/// one. Without this the same `Tab` would also cycle agents and the same
/// `Enter` would also send the prompt's draft.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record the
///   last draw wrote.
///
/// # Returns
///
/// `true` while a plan widget's button had the focus.
#[must_use]
pub fn holds_keyboard(ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let slot = focus_id(ctx);
    ctx.data(|d| d.get_temp::<ButtonFocus>(slot))
        .is_some_and(|record| record.owns(focused))
}

/// Draw a pending plan as the inline widget and report the decision the reader
/// took this frame.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `body` - draws the plan itself into the card, above the action row. The
///   transcript passes its own Markdown renderer, so the plan is drawn exactly
///   as a reply is.
///
/// # Returns
///
/// `Some(action)` when the reader pressed one of the four buttons this frame,
/// `None` while the plan is still awaiting review. The decision is never
/// applied here: the caller resolves it through app-core's single path.
pub fn pending_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    body: impl FnOnce(&mut egui::Ui),
) -> Option<PlanAction> {
    let mut focus = ButtonFocus::current(ui.ctx(), ui.ctx().cumulative_frame_nr());
    let decision = card_frame(CardKind::Outlined, palette)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(PLAN_WAITING_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant))
                    .strong(),
            );
            ui.add_space(space::SM);
            // The plan is read, not operated, so it takes no `Tab` stop: a
            // keyboard reader reaches the buttons without tabbing through the
            // text.
            body(ui);
            ui.add_space(space::MD);
            actions_ui(ui, palette, &mut focus)
        })
        .inner;
    let slot = focus_id(ui.ctx());
    ui.ctx().data_mut(|d| d.insert_temp(slot, focus));
    decision.map(|decision| PlanAction { decision })
}

/// Draw the record that replaces a plan's widget once it is settled.
///
/// The record names the decision and nothing else: the plan text is already in
/// the transcript message the widget was anchored after, so repeating it would
/// draw the plan twice. Nothing on it responds to a click, so a settled plan
/// can never be decided again.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `decision` - the decision the reader took.
pub fn settled_ui(ui: &mut egui::Ui, palette: &Palette, decision: PlanDecision) {
    card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(format!("{PLAN_SETTLED_LABEL}: {}", decision.label()))
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    });
}

/// The four buttons of [`BUTTONS`], added right to left so the primary action
/// sits at the right edge.
///
/// The row wraps ([`dialog_actions_wrapped`]) rather than overflowing: the card
/// is drawn in a transcript pane the reader can narrow, and each Material
/// button reserves its whole label width, so a one-line row would put `Approve`
/// and `Reject` outside the pane, where vertical scrolling cannot reach them.
/// Wrapping still adds the buttons in `BUTTONS` order, so `Implement` keeps the
/// right edge and the row reads the same at any width.
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `palette` - the colours.
/// * `focus` - this frame's `Tab` stops, which each button joins.
///
/// # Returns
///
/// The decision whose button was activated this frame, if any.
fn actions_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    focus: &mut ButtonFocus,
) -> Option<PlanDecision> {
    let mut decision = None;
    dialog_actions_wrapped(ui, |ui| {
        for (label, kind, chosen) in BUTTONS {
            let response = button(ui, palette, kind, None, label);
            focus.add(response.id);
            if response.clicked() {
                decision = Some(chosen);
            }
        }
    });
    decision
}

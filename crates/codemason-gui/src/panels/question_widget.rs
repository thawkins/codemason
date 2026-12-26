//! The inline question widget: a pending question drawn as a card in the
//! transcript of the session that asked it (spec `userquestion` FR-001,
//! FR-002).
//!
//! The card is composed from [`crate::material`] components: an outlined
//! [`crate::material::card`] holding the question text, either one selectable
//! [`crate::material::list::list_item`] per option or one
//! [`crate::material::text_field::outlined_text_field`] for a free-text
//! question, the Select/Submit and Dismiss [`crate::material::button`]s in the
//! Material action row, and the countdown of a timed question as a hint. A
//! masked field is used for a secret question (FR-021), so a credential is
//! never painted in clear text.
//!
//! # Per-question state
//!
//! The selection and the typed draft belong to the question, never to the
//! session (FR-003): they are kept in egui's temporary memory under
//! `(session_id, request_id)`, so two pending questions drawn at once cannot
//! read each other's selection, draft or editor, and a question keeps its
//! state across frames without any process-wide registry (NFR-002). The state
//! is seeded on the frame the question is first drawn from its resolved
//! default, which is also the option a timeout answers with, so the marker and
//! the timeout cannot disagree (FR-024).
//!
//! # What the widget reports
//!
//! [`pending_ui`] draws and returns what the reader asked for this frame - an
//! [answer](QuestionChoice::Answer) or a
//! [dismissal](QuestionChoice::Dismiss) - carrying the request id it belongs
//! to, so the caller publishes it for that request and no other (FR-026). It
//! performs no answer itself: the transcript view collects the choice and
//! [`crate::panels::messages::MessagesView::apply_actions`] publishes it
//! through app-core's single answer path (FR-004, FR-009, FR-011).
//!
//! # The settled record
//!
//! Once a question is no longer pending, [`settled_ui`] draws the record that
//! replaces it (FR-005, FR-030): a filled card naming the question, the answer
//! that was sent and how the question ended, with the outcome as a
//! [`crate::material::badge`]. Nothing on it responds to a click and it holds
//! no Select or Dismiss control, because nothing about it can be answered any
//! more. A secret question's record states only that it was answered, never
//! the credential (FR-021).
//!
//! # The answer delay
//!
//! For the first [`codemason_app_core::app::QUESTION_ANSWER_DELAY`] after a
//! widget first appears, everything that can *answer* the question - the option
//! rows and the Select/Submit and Dismiss controls - is drawn disabled, so a
//! click aimed at a question that has just settled cannot answer its
//! replacement before the reader has seen it (FR-018). The card, the question
//! text, a free-text field's typing and the countdown stay usable throughout, so
//! the reader can see what is being asked and start composing a reply while the
//! controls are still disabled. The delay is the question's own: app-core stamps
//! it when the widget is first drawn and reports each question's answerability
//! separately, so one question's delay never gates another (FR-003).
//!
//! A timed question shows the time left before it settles itself, named for
//! what that settlement will be - the default option's text, or a dismissal for
//! a question with no options (FR-019). The countdown stays visible while the
//! controls are still disabled, so the reader can see both what is being asked
//! and when it will settle on its own.
//!
//! # Clicking an option
//!
//! A click on an option row records it as *that question's* selection, and a
//! click on a row the reader has already selected submits it as the answer
//! (FR-010), so a double click answers in one gesture. The selection belongs
//! to the question, never to the session: a double click in one widget can
//! only answer the request it was drawn for, and a widget drawn beside it
//! keeps its own selection (FR-003, NFR-002).
//!
//! Only a click the reader made counts as "already selected". The resolved
//! default the widget is seeded with is highlighted (FR-024) but unchosen, so
//! a first click on it merely selects it; otherwise a reader aiming at the
//! marked row would answer the question with it before ever reaching Select.
//!
//! # Keys
//!
//! The widget adds no window-wide chord and takes no key at window scope
//! (FR-016, FR-027). Its controls are ordinary egui widgets, so `Tab` and
//! `Shift+Tab` walk them in draw order - the option rows, then `Select` or
//! `Submit`, then `Dismiss` - and `Enter` (or `Space`) activates the one that
//! holds the focus, exactly as a click does (FR-023). The question text is not
//! a control, so it is not a stop on that walk: a keyboard reader is never made
//! to tab through static text to reach the answering controls.
//!
//! A press that navigates or activates belongs to the focused control, so it
//! must not also run a window-wide action. [`holds_keyboard`] reports that one
//! of the widget's controls held the focus when it last drew, and the prompt
//! turns that into `keys::Focus::QuestionWidget`, which keeps `Tab`,
//! `Shift+Tab`, `Enter` and `Space` in egui's input. Without it the same
//! `Tab` would also cycle agents and the same `Enter` would also send the
//! prompt's draft - the two things FR-023 and TC-012 forbid.
//!
//! Dependencies: `egui`, [`crate::material`], [`crate::metrics`] and
//! [`crate::palette`].

use codemason_app_core::app::{PendingQuestion, QuestionOutcome};
use codemason_types::strutil::format_mmss;
use egui::{CornerRadius, Id, RichText, WidgetInfo};

use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::dialog::dialog_actions;
use crate::material::list::list_item;
use crate::material::paint_focus_ring;
use crate::material::text_field::{outlined_secret_field_with_id, outlined_text_field_with_id};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::window_slot::window_slot;

/// The card's kicker line: it tells the reader, and a screen reader, that the
/// agent is waiting for an answer (FR-006).
pub const AGENT_WAITING_LABEL: &str = "Agent is waiting for an answer";

/// Accessible label of the option list (FR-006).
pub const OPTIONS_LABEL: &str = "Options";

/// Accessible label of the free-text answer field (FR-006).
pub const ANSWER_LABEL: &str = "Answer";

/// The trailing text marking the option a timed question answers by default.
pub const DEFAULT_MARK: &str = "(default)";

/// The button that answers with the selected option (FR-002).
pub const SELECT_OPTION: &str = "Select";

/// The button that answers a free-text question with the typed text (FR-002).
pub const SUBMIT: &str = "Submit";

/// The button that dismisses the question (FR-002, FR-011).
pub const DISMISS: &str = "Dismiss";

/// The word a countdown uses when the question has no options, so the reader
/// knows what an untouched question ends as (FR-019, FR-028).
pub const DISMISSAL_WORD: &str = "dismissal";

/// The settled card's kicker line: it tells the reader, and a screen reader,
/// that the question below is finished rather than waiting (FR-005). It names
/// no outcome, because the outcome has its own badge beside it.
pub const QUESTION_SETTLED_LABEL: &str = "Question settled";

/// The label on the answer line of a settled record (FR-005).
pub const SETTLED_ANSWER_LABEL: &str = "Answer";

/// What a settled record shows for a secret question's answer: the fact that
/// it was answered, never the credential (FR-021).
pub const SECRET_ANSWER_PLACEHOLDER: &str = "(secret answer, not shown)";

/// The card that replaces a pending question once it is no longer pending: a
/// non-interactive record naming the question, the answer that was sent and
/// how the question ended (FR-005, FR-030).
///
/// Its fields are borrowed from the transcript block, so drawing one costs no
/// copy of the question or the answer.
#[derive(Debug, Clone, Copy)]
pub struct SettledQuestionBlock<'a> {
    /// The request id that settled, so a renderer holding a stale request can
    /// name the record that replaced it (FR-030).
    pub request_id: &'a str,
    /// The question text as the agent asked it.
    pub question: &'a str,
    /// The answer that was published. Empty for a secret question.
    pub response: &'a str,
    /// How the question ended.
    pub outcome: QuestionOutcome,
    /// Whether the answer was a credential, so only the fact that the question
    /// was answered is shown (FR-021).
    pub secret: bool,
}

impl SettledQuestionBlock<'_> {
    /// The text the record shows for its answer: the published answer, or the
    /// placeholder for a secret one, which is never painted (FR-021).
    ///
    /// # Returns
    ///
    /// The answer line's text.
    #[must_use]
    fn answer_text(&self) -> &str {
        if self.secret {
            SECRET_ANSWER_PLACEHOLDER
        } else {
            self.response
        }
    }
}

/// Everything the widget draws for one pending question.
///
/// Its fields are borrowed from the transcript block, so drawing one costs no
/// copy of the question, its options or the answer.
#[derive(Debug, Clone, Copy)]
pub struct QuestionBlock<'a> {
    /// The request id an answer must carry back to the agent.
    pub request_id: &'a str,
    /// The question text as the agent asked it.
    pub question: &'a str,
    /// One row per option, empty for a free-text question.
    pub options: &'a [String],
    /// The resolved default option's index; `None` when there are no options.
    pub default_index: Option<usize>,
    /// Absolute deadline (Unix milliseconds) the question settles at on its
    /// own, when it has one (FR-019).
    pub expire_at_ms: Option<u64>,
    /// Whether the typed answer is a credential and must be masked (FR-021).
    pub secret: bool,
    /// Whether this question's answer delay has passed, so its controls may
    /// answer it. `false` while the question has just appeared, which draws
    /// them disabled (FR-018).
    pub answerable: bool,
}

/// What the reader asked the widget to do this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionChoice {
    /// Answer with this text: the selected option's text, or the typed draft.
    Answer(String),
    /// Dismiss the question (FR-011).
    Dismiss,
}

/// A choice made in one pending question's widget, for that question's own
/// request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionAction {
    /// The request the choice belongs to, so it is answered for that request
    /// and never for the focused session (FR-026).
    pub request_id: String,
    /// What the reader chose.
    pub choice: QuestionChoice,
}

/// One question's editing state, kept in egui's temporary memory (FR-003).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct WidgetState {
    /// The text typed into a free-text answer field.
    draft: String,
    /// The index of the selected option.
    selected: usize,
    /// Whether the reader has clicked a row, so the highlight is their choice
    /// rather than the resolved default the widget was seeded with. Only a
    /// click on a row the reader already chose submits it (FR-010).
    chosen: bool,
}

impl WidgetState {
    /// The state a question starts in: no draft, and its resolved default
    /// selected, so the highlighted row is the one a timeout answers with
    /// (FR-024).
    ///
    /// The seeded selection is not the reader's choice, so the first click on
    /// it only selects it (FR-010).
    ///
    /// # Arguments
    ///
    /// * `default_index` - the question's resolved default option, `None` for
    ///   a free-text question.
    ///
    /// # Returns
    ///
    /// The question's initial editing state.
    fn seeded(default_index: Option<usize>) -> Self {
        Self {
            draft: String::new(),
            selected: default_index.unwrap_or(0),
            chosen: false,
        }
    }
}

/// The temporary-memory id of one question's editing state.
///
/// # Arguments
///
/// * `session` - the asking session's id.
/// * `request_id` - the question's request id.
///
/// # Returns
///
/// The id its [`WidgetState`] is stored under, keyed by
/// `(session_id, request_id)` so no two questions share one (NFR-002).
fn state_id(session: &str, request_id: &str) -> Id {
    Id::unique(("question_widget_state", session, request_id))
}

/// The temporary-memory id of the list of questions whose editing state is
/// stored, so [`reconcile`] can find them without drawing anything.
fn held_id() -> Id {
    Id::unique("question_widget_held")
}

/// Drop the editing state of the questions of one session that are no longer
/// pending. That of the other sessions stays: each is drawn in a window of its
/// own, which knows only its own questions, and an answer that is half written
/// there must not be lost.
///
/// Runs apart from drawing the questions (`reconcile_all`): a
/// question that settles or expires while its card is scrolled off-screen, or
/// while its session is parked, is never drawn as a widget or a settled card
/// again, so cleanup tied to drawing would leave its draft - a credential, for a
/// secret question - in memory for the life of the process (audit GU-02).
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the state.
/// * `session` - the id of the session that is drawn, as [`pending_ui`] gets it.
/// * `pending` - its pending questions, whose state is kept.
pub fn reconcile(ctx: &egui::Context, session: &str, pending: &[PendingQuestion]) {
    let held = ctx.data(|d| d.get_temp::<Vec<(String, String)>>(held_id()));
    let Some(held) = held else {
        return;
    };
    let (kept, over): (Vec<_>, Vec<_>) = held.into_iter().partition(|(asking, request_id)| {
        asking != session || pending.iter().any(|q| q.id() == request_id)
    });
    for (session, request_id) in &over {
        forget(ctx, session, request_id);
    }
    ctx.data_mut(|d| d.insert_temp(held_id(), kept));
}

/// [`reconcile`] for every session with stored state, also one that is parked,
/// behind another tab or closed, and so never drawn again. The shell calls it in
/// every wake, drawn or not.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the state.
/// * `pending` - the pending questions of a session, by its id as
///   [`pending_ui`] gets it; none for a session that is not open.
pub(crate) fn reconcile_all<'a>(
    ctx: &egui::Context,
    pending: impl Fn(&str) -> &'a [PendingQuestion],
) {
    let held = ctx.data(|d| d.get_temp::<Vec<(String, String)>>(held_id()));
    for (session, _) in held.into_iter().flatten() {
        reconcile(ctx, &session, pending(&session));
    }
}

/// Drop one question's editing state from egui memory: its selection and
/// typed draft, and the answer editor's caret and undo history.
///
/// Called when the question is answered here, and by [`reconcile`] once it
/// is no longer pending, so a draft - a credential, for a secret question -
/// does not stay in memory once the question is over (audit GU-02).
/// Forgetting a question that holds nothing is a no-op.
///
/// # Arguments
///
/// * `ctx` - the context whose memory holds the state.
/// * `session` - the asking session's id.
/// * `request_id` - the question's request id.
pub fn forget(ctx: &egui::Context, session: &str, request_id: &str) {
    ctx.data_mut(|d| {
        d.remove::<WidgetState>(state_id(session, request_id));
        d.remove::<egui::text_edit::TextEditState>(answer_field_id(session, request_id));
    });
}

/// Test hook: the draft one question still holds in egui memory, and whether
/// its answer editor's state (caret, undo history) is still stored
/// (`tests/test_question_secret_answer.rs`, audit GU-02).
#[doc(hidden)]
#[must_use]
pub fn held_state_for_test(
    ctx: &egui::Context,
    session: &str,
    request_id: &str,
) -> (Option<String>, bool) {
    let draft = ctx.data(|d| {
        d.get_temp::<WidgetState>(state_id(session, request_id))
            .map(|state| state.draft)
    });
    let editor = egui::TextEdit::load_state(ctx, answer_field_id(session, request_id)).is_some();
    (draft, editor)
}

/// The editor id of one question's answer field, so several answer fields
/// drawn at once each keep their own editor, cursor and focus.
///
/// # Arguments
///
/// * `session` - the asking session's id.
/// * `request_id` - the question's request id.
///
/// # Returns
///
/// The id of that question's answer editor.
fn answer_field_id(session: &str, request_id: &str) -> Id {
    Id::unique(("question_widget_answer", session, request_id))
}

/// The temporary-memory id of the widget's keyboard-focus record.
///
/// One record for the whole transcript of a window rather than one per
/// question, because the question the answer must go to is the one whose control
/// held the focus, which the record names by its request id.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The id [`holds_keyboard`] reads and the renderers write.
fn focus_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("question_widget_controls"))
}

/// The `Tab` stops the widget's controls had on the frame that last drew them.
///
/// Recorded per frame and read by [`holds_keyboard`] before the next frame's
/// keys are routed, so the question that owns a `Tab` press is the one whose
/// control held the focus when the reader saw it, not whatever is focused after
/// egui has already moved it on.
#[derive(Debug, Clone, Default)]
struct ControlFocus {
    /// The egui frame the record was written in, so a new frame starts a new
    /// record and a question that stopped being drawn leaves no stop behind.
    frame: u64,
    /// The request each registered control's question belongs to; its keys
    /// are the egui ids of every control the draw registered.
    owner: std::collections::HashMap<Id, String>,
}

impl ControlFocus {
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
    /// This frame's record, to add this draw's controls to.
    fn current(ctx: &egui::Context, frame: u64) -> Self {
        let slot = focus_id(ctx);
        ctx.data(|d| d.get_temp::<Self>(slot))
            .filter(|record| record.frame == frame)
            .unwrap_or(Self {
                frame,
                ..Self::default()
            })
    }

    /// Add one control of `request_id`'s question to the record.
    ///
    /// # Arguments
    ///
    /// * `control` - the egui id of the option row, button or field.
    /// * `request_id` - the question that control belongs to.
    fn add(&mut self, control: Id, request_id: &str) {
        self.owner.insert(control, request_id.to_string());
    }

    /// The request id of the widget whose control `control` is, if this record
    /// registered it.
    ///
    /// # Arguments
    ///
    /// * `control` - the egui id egui reports as focused.
    ///
    /// # Returns
    ///
    /// The question's request id, or `None` for a widget this module never
    /// drew.
    fn owner_of(&self, control: Id) -> Option<&str> {
        self.owner.get(&control).map(String::as_str)
    }
}

/// Whether one of the question widgets' controls held the keyboard focus when
/// it last drew, and which question that was.
///
/// `Tab`, `Shift+Tab`, `Enter` and `Space` belong to a focused control (FR-023):
/// the first two walk the widget's controls, the last two activate the focused
/// one. The prompt turns this into `crate::keys::Focus::QuestionWidget` so the
/// key router keeps those presses in egui's input instead of forwarding them,
/// which would also cycle agents (the window-wide `Tab`) or send the prompt's
/// draft (the window-wide `Enter`) - both forbidden by FR-023 and TC-012.
///
/// # Arguments
///
/// * `ctx` - the frame's context, whose temporary memory holds the record the
///   last draw wrote.
///
/// # Returns
///
/// The request id of the question whose control had the focus, or `None` when
/// no widget control held it.
#[must_use]
pub fn holds_keyboard(ctx: &egui::Context) -> Option<String> {
    let focused = ctx.memory(|m| m.focused())?;
    let slot = focus_id(ctx);
    let record = ctx.data(|d| d.get_temp::<ControlFocus>(slot))?;
    record.owner_of(focused).map(str::to_string)
}

/// The countdown of a timed question, named for what the settlement will be
/// (FR-019).
///
/// # Arguments
///
/// * `expire_at_ms` - the question's deadline, in Unix milliseconds.
/// * `now_ms` - the current time, in Unix milliseconds.
/// * `settles_to` - the default option's text for a question that has options,
///   `None` for one that settles as a dismissal (FR-028).
///
/// # Returns
///
/// `(1:58 to jest)` or `(1:58 to dismissal)` while there is time left, then
/// what the settlement is doing once the deadline is due.
#[must_use]
pub fn countdown_text(expire_at_ms: u64, now_ms: u64, settles_to: Option<&str>) -> String {
    let target = settles_to.unwrap_or(DISMISSAL_WORD);
    let remaining = expire_at_ms.saturating_sub(now_ms) / 1000;
    if remaining == 0 {
        return format!("(auto-answering {target}...)");
    }
    format!("({} to {target})", format_mmss(remaining))
}

/// Draw one pending question as the inline widget and report what the reader
/// chose this frame (FR-002, FR-006).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `session` - the asking session's id, which keys the question's own
///   editing state (FR-003).
/// * `block` - what to draw: the question, its options, its default, its
///   deadline, whether it is secret, and whether its answer delay has passed.
///
/// # Returns
///
/// `Some(action)` when the reader answered or dismissed the question this
/// frame, `None` while it is still pending. The action is never published
/// here: the caller answers it through app-core's single answer path (FR-004).
pub fn pending_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    session: &str,
    block: &QuestionBlock<'_>,
) -> Option<QuestionAction> {
    let key = state_id(session, block.request_id);
    // A question's own state, seeded on the frame it is first drawn: the
    // resolved default is what it starts on, and its draft starts empty.
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<WidgetState>(key))
        .unwrap_or_else(|| WidgetState::seeded(block.default_index));
    // This frame's `Tab` stops, extended by this question's controls as they
    // are drawn (FR-023).
    let mut focus = ControlFocus::current(ui.ctx(), ui.ctx().cumulative_frame_nr());
    let choice = card_frame(CardKind::Outlined, palette)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(AGENT_WAITING_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant))
                    .strong(),
            );
            ui.add_space(space::XS);
            // The question is read, not operated: it takes no `Tab` stop, so a
            // keyboard reader reaches the controls without tabbing through
            // static text (FR-023).
            ui.label(
                RichText::new(block.question)
                    .size(text_size::BODY)
                    .color(rgb(palette.m3.on_surface)),
            );
            ui.add_space(space::MD);
            // What can answer the question - the option rows and the
            // Select/Submit and Dismiss controls - waits out the question's own
            // answer delay, so a click aimed at a question that has just settled
            // cannot answer the one that replaced it unseen (FR-018). The card,
            // the question text, a free-text field's typing and the countdown
            // stay usable, so the reader can see what is being asked and start
            // composing a reply while the controls are still disabled.
            let choice = if block.options.is_empty() {
                free_text_ui(ui, palette, session, block, &mut state, &mut focus)
            } else {
                options_ui(ui, palette, block, &mut state, &mut focus)
            };
            if let Some(expire_at_ms) = block.expire_at_ms {
                ui.add_space(space::SM);
                ui.label(
                    RichText::new(countdown_text(
                        expire_at_ms,
                        codemason_app_core::text_utils::now_unix_ms(),
                        default_text(block),
                    ))
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant)),
                );
            }
            choice
        })
        .inner;
    if choice.is_some() {
        // Answered: its draft (a credential, for a secret question) and the
        // editor's undo history must not outlive it in egui memory.
        forget(ui.ctx(), session, block.request_id);
    } else {
        ui.ctx().data_mut(|d| {
            d.insert_temp(key, state);
            // Listed so `reconcile` can drop it once the question is over,
            // whether or not its card is drawn again.
            let held = d.get_temp_mut_or_default::<Vec<(String, String)>>(held_id());
            if !held
                .iter()
                .any(|(s, id)| s == session && id == block.request_id)
            {
                held.push((session.to_string(), block.request_id.to_string()));
            }
        });
    }
    let slot = focus_id(ui.ctx());
    ui.ctx().data_mut(|d| d.insert_temp(slot, focus));
    choice.map(|choice| QuestionAction {
        request_id: block.request_id.to_string(),
        choice,
    })
}

/// Draw a settled record: the non-interactive card that replaces a pending
/// question once it is no longer pending (FR-005, FR-030).
///
/// The card names the question, the answer that was sent and how the question
/// ended, with the outcome as a [`badge`]. It holds no Select or Dismiss
/// control and nothing on it responds to a click, so a question that has
/// settled can never be answered twice (FR-007, FR-030). A secret question
/// shows only that it was answered, never the credential (FR-021).
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the card fills its available width.
/// * `palette` - the colours.
/// * `block` - the record to draw: the question, the answer and the outcome.
pub fn settled_ui(ui: &mut egui::Ui, palette: &Palette, block: &SettledQuestionBlock<'_>) {
    let answer = block.answer_text();
    card_frame(CardKind::Filled, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(QUESTION_SETTLED_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant))
                    .strong(),
            );
            badge(
                ui,
                palette,
                outcome_tone(block.outcome),
                block.outcome.label(),
            );
        });
        ui.add_space(space::XS);
        ui.label(
            RichText::new(block.question)
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface)),
        );
        ui.add_space(space::XS);
        ui.label(
            RichText::new(format!("{SETTLED_ANSWER_LABEL}: {answer}"))
                .size(text_size::BODY)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    });
}

/// The badge tone an outcome is shown in: a chosen answer is the positive
/// one, a timed-out question the neutral one, a dismissal no emphasis at all.
///
/// # Arguments
///
/// * `outcome` - how the question ended.
///
/// # Returns
///
/// The tone its badge is drawn in.
fn outcome_tone(outcome: QuestionOutcome) -> BadgeTone {
    match outcome {
        QuestionOutcome::Answered => BadgeTone::Success,
        QuestionOutcome::TimedOut => BadgeTone::Secondary,
        QuestionOutcome::Dismissed => BadgeTone::Neutral,
    }
}

/// The option rows and the action row of a question that carries options:
/// a click selects a row, Select answers with the highlighted option and
/// Dismiss ends the question unanswered (FR-002, FR-010, FR-011).
///
/// Both the rows and the action row are drawn disabled until the question's
/// answer delay has passed (FR-018), so an option cannot be chosen - let alone
/// answered - from a click aimed at the question this one replaced.
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `palette` - the colours.
/// * `block` - the question being drawn.
/// * `state` - its own editing state, which a row click updates.
/// * `focus` - this frame's `Tab` stops, which the rows and the action row
///   join as ordinary focusable controls (FR-023).
///
/// # Returns
///
/// The answer a row click submitted, otherwise what the action row asked for
/// this frame, otherwise `None`.
fn options_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    block: &QuestionBlock<'_>,
    state: &mut WidgetState,
    focus: &mut ControlFocus,
) -> Option<QuestionChoice> {
    ui.add_enabled_ui(block.answerable, |ui| {
        options_controls_ui(ui, palette, block, state, focus)
    })
    .inner
}

/// The option rows, the Select control and the Dismiss control of a question
/// that carries options, drawn enabled.
///
/// Split from [`options_ui`] so the answering surface alone can be wrapped in
/// the answer-delay gate without indenting the row and action logic under it.
///
/// # Arguments
///
/// * `ui` - the card's ui, enabled.
/// * `palette` - the colours.
/// * `block` - the question being drawn.
/// * `state` - its own editing state, which a row click updates.
/// * `focus` - this frame's `Tab` stops, which the rows and the action row
///   join.
///
/// # Returns
///
/// The answer a row click submitted, otherwise what the action row asked for
/// this frame, otherwise `None`.
fn options_controls_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    block: &QuestionBlock<'_>,
    state: &mut WidgetState,
    focus: &mut ControlFocus,
) -> Option<QuestionChoice> {
    // The answer a row click submitted this frame (FR-010).
    let mut submitted = None;
    let rows = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, option) in block.options.iter().enumerate() {
                let mark = (block.default_index == Some(index)).then_some(DEFAULT_MARK);
                let row = list_item(ui, palette, option, None, mark, index == state.selected);
                focus.add(row.id, block.request_id);
                // A row reached by `Tab` shows the Material focus ring, as a
                // button does, so a keyboard reader can see which option `Enter`
                // will select (FR-023).
                if row.has_focus() {
                    paint_focus_ring(ui, &row, CornerRadius::same(radius::SM), palette);
                }
                // `clicked()` is the pointer's press or Enter/Space on the
                // focused row, so the keyboard selects exactly as a click does
                // (FR-023).
                if row.clicked() {
                    // A click on the row this question's reader already chose
                    // submits it, so two clicks on one row - or a double
                    // click - answer (FR-010). Any other row only becomes
                    // this question's selection: a stray click on an unchosen
                    // option, including the marked default the widget starts
                    // on, answers nothing.
                    if state.chosen && index == state.selected {
                        submitted = Some(option.clone());
                    } else {
                        state.selected = index;
                        state.chosen = true;
                    }
                }
            }
        })
        .response;
    rows.widget_info(|| WidgetInfo::labeled(egui::Role::List, true, OPTIONS_LABEL));
    ui.add_space(space::MD);
    let selected = block.options.get(state.selected).cloned();
    let action = action_row(ui, palette, block.request_id, SELECT_OPTION, focus, || {
        selected.clone()
    });
    submitted.map(QuestionChoice::Answer).or(action)
}

/// The answer field and the action row of a question with no options: Submit
/// answers with the typed text and Dismiss ends the question unanswered
/// (FR-002, FR-011).
///
/// The field itself stays usable, so the reader can start composing a reply at
/// once, but the Submit and Dismiss controls are drawn disabled until the
/// question's answer delay has passed (FR-018).
///
/// A secret question's field is the masked editor (FR-021): every character it
/// holds is painted as a bullet and the editor never reports the text as its
/// value, so a credential is neither drawn nor read out. Nothing about the
/// masking changes the answer that is published - the waiting caller is the one
/// that needs the password - and the settled record that replaces the widget
/// carries only the fact that the question was answered, because app-core's
/// record keeps no text for a secret question (FR-021).
///
/// Enter in the field answers the question it belongs to, so a reader who is
/// already typing never has to reach for the mouse (FR-023). The field is an
/// ordinary single-line editor, which surrenders the keyboard focus on Enter
/// and reports it as [`egui::Response::lost_focus`]; the press is read here,
/// with the field's own state, and adds nothing at window scope (FR-016,
/// FR-027). It answers only once the question's own delay has passed and only
/// when there is something to send, exactly as Submit does (FR-018).
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `palette` - the colours.
/// * `session` - the asking session's id, for the field's own editor id.
/// * `block` - the question being drawn.
/// * `state` - its own editing state, which typing updates.
/// * `focus` - this frame's `Tab` stops: the answer field and the action row
///   are focusable controls, so the field can be reached by `Tab` rather than
///   by a click alone (FR-023).
///
/// # Returns
///
/// What the action row asked for this frame, or the answer Enter submitted,
/// if anything.
fn free_text_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    session: &str,
    block: &QuestionBlock<'_>,
    state: &mut WidgetState,
    focus: &mut ControlFocus,
) -> Option<QuestionChoice> {
    let field = answer_field_id(session, block.request_id);
    let field_response = if block.secret {
        // A credential is masked as it is typed and never painted in clear
        // text (FR-021).
        outlined_secret_field_with_id(
            ui,
            palette,
            field,
            ANSWER_LABEL,
            &mut state.draft,
            None,
            false,
        )
    } else {
        outlined_text_field_with_id(
            ui,
            palette,
            field,
            ANSWER_LABEL,
            &mut state.draft,
            None,
            false,
        )
    };
    // The editor is the field's `Tab` stop: `Tab` from the prompt reaches it and
    // `Tab` again leaves for Submit (FR-023).
    focus.add(field_response.id, block.request_id);
    ui.add_space(space::MD);
    let typed = state.draft.trim().to_string();
    let action = ui
        .add_enabled_ui(block.answerable, |ui| {
            action_row(ui, palette, block.request_id, SUBMIT, focus, || {
                (!typed.is_empty()).then_some(typed.clone())
            })
        })
        .inner;
    // Enter typed into the answer field is this question's answer (FR-023).
    // The delay is part of it: an Enter aimed at the question this one replaced
    // must not answer it unseen (FR-018), and an empty draft has nothing to
    // send, as Submit's own emptiness check says.
    let entered = block.answerable
        && !typed.is_empty()
        && field_response.lost_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter));
    // What the action row reported comes first: a click on Submit or Dismiss is
    // the reader's explicit choice for this frame.
    action.or_else(|| entered.then_some(QuestionChoice::Answer(typed)))
}

/// A question's action row: the answering control (`Select` or `Submit`) and
/// Dismiss, in the Material action layout, so the answering control is the
/// rightmost and confirming one.
///
/// Both buttons are ordinary focusable controls, so `Tab` from the last option
/// row or the answer field reaches `Select`/`Submit` and then `Dismiss`, and
/// `Enter` or `Space` on the focused one presses it, which `clicked()` reports
/// exactly as a pointer click does (FR-023).
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `palette` - the colours.
/// * `request_id` - the question the two buttons belong to, for this frame's
///   `Tab` stops.
/// * `confirm` - the answering control's label.
/// * `focus` - this frame's `Tab` stops, which each button joins.
/// * `response` - the answer the answering control submits, `None` when there
///   is nothing to answer with yet (an empty draft).
///
/// # Returns
///
/// The answer when the answering control was activated with one, the
/// dismissal when Dismiss was activated, `None` while neither was.
fn action_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    request_id: &str,
    confirm: &str,
    focus: &mut ControlFocus,
    response: impl FnOnce() -> Option<String>,
) -> Option<QuestionChoice> {
    let mut answered = false;
    let mut dismissed = false;
    dialog_actions(ui, |ui| {
        let answer_button = button(ui, palette, ButtonKind::Filled, None, confirm);
        focus.add(answer_button.id, request_id);
        answered = answer_button.clicked();
        let dismiss_button = button(ui, palette, ButtonKind::Text, None, DISMISS);
        focus.add(dismiss_button.id, request_id);
        dismissed = dismiss_button.clicked();
    });
    if dismissed {
        return Some(QuestionChoice::Dismiss);
    }
    answered
        .then(response)
        .flatten()
        .map(QuestionChoice::Answer)
}

/// The option text a timed question answers with, for the countdown to name
/// (FR-019).
///
/// # Arguments
///
/// * `block` - the question being drawn.
///
/// # Returns
///
/// Its resolved default option's text, or `None` for a question with no
/// options, which settles as a dismissal instead (FR-028).
fn default_text<'b>(block: &QuestionBlock<'b>) -> Option<&'b str> {
    block
        .default_index
        .and_then(|index| block.options.get(index))
        .map(String::as_str)
}

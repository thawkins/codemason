//! Tests that the question widget and the transcript drawing it never panic
//! and never index unchecked data (spec `userquestion` NFR-004).
//!
//! NFR-004's "no unchecked indexing" is what these pin on the render side: a
//! block whose `default_index` names an option the list no longer holds (the
//! block is a snapshot, so it can disagree with the list it was built from), a
//! selection seeded from that index, a countdown naming a default that is not
//! there, and an `answerable` slice shorter than the question list the caller
//! passed. Every one of them must draw, report nothing it cannot answer with,
//! and leave the window interactive - never panic, never index past the end.
//!
//! The block is built by hand here on purpose: `TranscriptBlock::question`
//! clamps the default, so the only way to reach the widget with an index it
//! cannot read is to hand it one, which is exactly the defensive case the
//! widget has to survive.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, PendingQuestion, QuestionOutcome, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{
    DISMISS, QuestionBlock, QuestionChoice, SELECT_OPTION, SUBMIT, SettledQuestionBlock,
    countdown_text, pending_ui, settled_ui,
};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The focused session's id.
const SESSION: &str = "session-question-no-panic-gui";

/// The app, the view and what the last frame's widget reported.
struct State {
    app: App,
    view: MessagesView,
    /// The choice the widget reported on the last frame, if any.
    choice: Option<QuestionChoice>,
}

/// An app whose focused session is [`SESSION`].
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// A pending question in [`SESSION`]: `id`, its text and its options (free text
/// when empty).
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: SESSION.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// The parts of a [`QuestionBlock`], owned, so a harness closure (which must be
/// `'static`) can build the borrowed block inside the frame it draws.
#[derive(Clone)]
struct BlockSpec {
    request_id: &'static str,
    question: &'static str,
    options: Vec<String>,
    default_index: Option<usize>,
}

impl BlockSpec {
    fn new(
        request_id: &'static str,
        question: &'static str,
        options: &[&str],
        default_index: Option<usize>,
    ) -> Self {
        Self {
            request_id,
            question,
            options: options.iter().map(|o| (*o).to_string()).collect(),
            default_index,
        }
    }

    /// The borrowed block for one frame.
    fn block(&self) -> QuestionBlock<'_> {
        QuestionBlock {
            request_id: self.request_id,
            question: self.question,
            options: &self.options,
            default_index: self.default_index,
            expire_at_ms: None,
            secret: false,
            answerable: true,
        }
    }
}

/// Draw the widget for `spec` in a bare harness, twice (so the seeded state
/// comes back out of temporary memory), and report the choice it made.
fn widget(spec: BlockSpec) -> Harness<'static, State> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            move |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                let block = spec.block();
                if let Some(action) = pending_ui(ui, &palette, SESSION, &block) {
                    state.choice = Some(action.choice);
                }
            },
            State {
                app: app(),
                view: MessagesView::default(),
                choice: None,
            },
        );
    harness.run();
    harness.run();
    harness
}

/// The choice the widget reported on the last frame.
fn choice(harness: &Harness<'static, State>) -> Option<QuestionChoice> {
    harness.state().choice.clone()
}

#[test]
fn test_a_default_index_past_the_end_of_the_options_is_never_indexed() {
    // A snapshot built before the list shrank: there is no option 99.
    let spec = BlockSpec::new("q-1", "Which?", &["alpha", "beta"], Some(99));

    // Drawing must not panic and must offer both real rows.
    let mut harness = widget(spec);
    assert_eq!(choice(&harness), None, "nothing is answered by drawing");
    harness.get_by_label(SELECT_OPTION);
    harness.get_by_label(DISMISS);

    // Select with an unreadable selection answers nothing rather than panicking
    // or indexing option 99.
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    assert_eq!(
        choice(&harness),
        None,
        "a selection outside the list answers nothing"
    );
}

#[test]
fn test_a_free_text_question_never_indexes_a_named_default() {
    // A free-text question has no options, so any index here is unreadable.
    let spec = BlockSpec::new("q-free", "What name?", &[], Some(9));

    let mut harness = widget(spec);
    // The free-text surface is drawn, and Submit with an empty draft answers
    // nothing.
    harness.get_by_label(SUBMIT);
    harness.get_by_label(DISMISS);
    harness.get_by_label(SUBMIT).click();
    harness.run();
    assert_eq!(
        choice(&harness),
        None,
        "an empty draft submits nothing, so no empty answer is published"
    );
}

#[test]
fn test_a_countdown_naming_an_absent_default_draws_the_dismissal_word() {
    // `countdown_text` is handed `None` when the block has no option at the
    // index it named, so the reader sees the dismissal, not an empty name.
    assert_eq!(countdown_text(2_000, 1_000, None), "(0:01 to dismissal)");
    assert_eq!(
        countdown_text(1_000, 1_000, None),
        "(auto-answering dismissal...)"
    );
    // Both clock extremes must hold up: the subtraction saturates rather than
    // overflowing, and the minute count is formatted without one.
    assert_eq!(
        countdown_text(u64::MAX, 0, Some("x")),
        "(307445734561825:51 to x)"
    );
    assert_eq!(
        countdown_text(0, u64::MAX, Some("x")),
        "(auto-answering x...)"
    );
}

#[test]
fn test_a_short_answerable_slice_disables_the_controls_and_draws() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 900.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                // An empty slice is shorter than the one pending question; the
                // transcript reads it with `.get(index)`, so the widget is drawn
                // disabled rather than panicking on `answerable[0]`.
                state.view.show_with_questions(
                    ui,
                    &state.app,
                    &palette,
                    &state.app.session.questions,
                    &[],
                );
            },
            State {
                app,
                view: MessagesView::default(),
                choice: None,
            },
        );
    harness.run();

    let select = harness.get_by_label(SELECT_OPTION);
    assert!(
        select.accesskit_node().is_disabled(),
        "a question the slice does not reach is drawn unanswerable, which is the safe direction"
    );
}

#[test]
fn test_a_settled_record_with_an_unknown_request_id_draws_without_answering() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 400.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                let block = SettledQuestionBlock {
                    request_id: "never-asked",
                    question: "Which?",
                    response: "yes",
                    outcome: QuestionOutcome::Answered,
                    secret: false,
                };
                settled_ui(ui, &palette, &block);
            },
            State {
                app: app(),
                view: MessagesView::default(),
                choice: None,
            },
        );
    harness.run();

    // The record draws, and offers nothing that could answer anything.
    harness.get_by_label_contains("Which?");
    assert!(harness.query_by_label(SELECT_OPTION).is_none());
    assert!(harness.query_by_label(SUBMIT).is_none());
    assert!(harness.query_by_label(DISMISS).is_none());
}

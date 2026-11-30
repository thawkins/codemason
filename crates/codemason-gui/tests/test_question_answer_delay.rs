//! Tests for the widget's answer delay and its countdown (spec `userquestion`
//! FR-018, FR-019).
//!
//! For the first `QUESTION_ANSWER_DELAY` after a widget first appears, every
//! control that could answer the question is drawn disabled, so a click aimed
//! at a question that has just settled cannot answer the one that replaced it
//! before the reader has seen it. The delay is each question's own, and it
//! starts when the widget is first drawn, never on arrival. The card, the
//! question and the countdown stay readable throughout: a timed question names
//! the time left and what the settlement will be, refreshed every second.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{
    App, PendingQuestion, QUESTION_ANSWER_DELAY, QuestionRequest, SessionView,
};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{
    AGENT_WAITING_LABEL, ANSWER_LABEL, DISMISS, DISMISSAL_WORD, SELECT_OPTION, SUBMIT,
    countdown_text,
};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The focused session's id.
const SESSION: &str = "session-answer-delay";

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 900 points that draws only the transcript.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 900.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// An app whose focused session is [`SESSION`], with its clock frozen so the
/// answer delay is deterministic.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    app
}

/// A pending question: `id`, its text, its options (free text when empty) and
/// its deadline.
fn question_at(
    id: &str,
    text: &str,
    options: &[&str],
    expire_at_ms: Option<u64>,
) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: SESSION.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms,
        secret: false,
    })
}

/// A pending question with no deadline, at `id`.
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    question_at(id, text, options, None)
}

/// Whether the control labelled `label` is drawn disabled.
fn disabled(harness: &Harness<'static, State>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_disabled()
}

#[tokio::test]
async fn test_answer_and_dismiss_are_disabled_until_the_delay_elapses() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();

    // On the first frame the widget has only just appeared, so its controls
    // cannot answer it yet (FR-018).
    assert!(
        disabled(&harness, SELECT_OPTION),
        "Select waits for the question's own answer delay"
    );
    assert!(disabled(&harness, DISMISS), "Dismiss waits too");
    // The question itself is readable throughout: the reader knows what is
    // being asked while the controls are still disabled.
    harness.get_by_label_contains("Which framework?");
    harness.get_by_label_contains(AGENT_WAITING_LABEL);

    // Past the question's own delay, the controls can answer it.
    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
    assert!(!disabled(&harness, SELECT_OPTION), "Select is usable now");
    assert!(!disabled(&harness, DISMISS), "Dismiss is usable now");
}

#[tokio::test]
async fn test_option_rows_are_disabled_until_the_delay_elapses() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();

    // A row cannot even be chosen before the delay: a click aimed at the row
    // that answered the previous question must not move this one's selection.
    assert!(disabled(&harness, "pytest"), "the marked default waits");
    assert!(disabled(&harness, "jest"), "every row waits");

    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
    assert!(!disabled(&harness, "pytest"), "the rows are usable now");
    assert!(!disabled(&harness, "jest"));
}

#[tokio::test]
async fn test_a_free_text_submit_waits_for_the_delay_but_the_field_does_not() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    harness.run();

    // The answering controls wait, but the reader may start composing at once.
    assert!(disabled(&harness, SUBMIT), "Submit waits");
    assert!(disabled(&harness, DISMISS), "Dismiss waits");
    assert!(
        !disabled(&harness, ANSWER_LABEL),
        "the answer field takes typing before the controls enable"
    );

    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
    assert!(!disabled(&harness, SUBMIT), "Submit is usable now");
}

#[tokio::test]
async fn test_the_delay_starts_when_the_widget_is_first_drawn() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    // A question that arrived a while ago but has only just been drawn must
    // still wait its own delay: the stamp is not the arrival (FR-018).
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY * 4);
    let mut harness = harness(app);
    harness.run();
    assert!(
        disabled(&harness, SELECT_OPTION),
        "no frontend drew the question until this frame, so nothing was answered early"
    );

    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
    assert!(!disabled(&harness, SELECT_OPTION));
}

#[tokio::test]
async fn test_each_question_keeps_its_own_answer_delay() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "First question?", &["one", "two"]));
    let mut harness = harness(app);
    harness.run();
    // The first question has been on screen for its own delay.
    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
    assert!(
        !disabled(&harness, SELECT_OPTION),
        "the first can be answered"
    );

    // A second question arrives now; its widget is drawn only from this frame,
    // so its delay has not started - while the first stays answerable (FR-003).
    harness.state_mut().app.session.questions.push(question(
        "q-2",
        "Second question?",
        &["three", "four"],
    ));
    harness.run();

    let selects: Vec<_> = harness.query_all_by_label(SELECT_OPTION).collect();
    assert_eq!(selects.len(), 2, "one Select per pending question");
    assert!(
        !selects[0].accesskit_node().is_disabled(),
        "the first question has waited out its own delay"
    );
    assert!(
        selects[1].accesskit_node().is_disabled(),
        "the second question's delay starts when its widget is first drawn"
    );
}

#[tokio::test]
async fn test_a_question_in_a_background_session_is_never_stamped() {
    let mut app = app();
    // A parked session's question is drawn nowhere, so its delay must not be
    // started by the focused transcript drawing the focused session.
    let mut parked = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    parked.session_id = Some("session-parked".to_string());
    parked.questions.push(PendingQuestion::new(QuestionRequest {
        id: "q-parked".to_string(),
        session_id: "session-parked".to_string(),
        question: "There?".to_string(),
        options: vec!["a".to_string()],
        default_index: Some(0),
        expire_at_ms: None,
        secret: false,
    }));
    app.background.insert_front(parked);

    let _ = app.note_questions_shown();
    let parked = app.background.iter().next().expect("parked view");
    assert!(
        parked.questions[0].shown_at.is_none(),
        "an off-screen question's delay waits until its session is focused"
    );
}

#[tokio::test]
async fn test_drawing_the_same_question_twice_does_not_push_the_delay_out() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();
    let shown = harness.state().app.session.questions[0].shown_at;
    assert!(shown.is_some(), "the first frame stamps the question");

    // Redrawing every frame keeps the first stamp, so the delay is measured
    // from the moment the question first appeared.
    harness.run();
    assert_eq!(
        harness.state().app.session.questions[0].shown_at,
        shown,
        "the first stamp wins"
    );
}

#[tokio::test]
async fn test_the_countdown_stays_visible_while_the_controls_are_disabled() {
    let mut app = app();
    let deadline = codemason_app_core::text_utils::now_unix_ms() + 120_000;
    app.session.questions.push(question_at(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        Some(deadline),
    ));
    let mut harness = harness(app);
    harness.run();

    // The reader sees what is being asked, when it settles on its own, and
    // that the controls are not ready yet - all at once (FR-019).
    assert!(disabled(&harness, SELECT_OPTION));
    harness.get_by_label_contains("to pytest");
    assert_eq!(
        countdown_text(deadline, deadline - 119_000, Some("pytest")),
        "(1:59 to pytest)"
    );
}

#[tokio::test]
async fn test_an_untimed_question_shows_no_countdown() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    harness.run();

    // A question with no deadline settles only when answered, so there is
    // nothing to count down to (FR-019). A countdown here would have to name
    // the dismissal this question never performs on its own.
    assert!(
        harness
            .query_by_label_contains(&format!("to {DISMISSAL_WORD}"))
            .is_none(),
        "an untimed question counts down to nothing"
    );
}

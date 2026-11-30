//! Tests for clicking an option row twice (spec `userquestion` FR-010,
//! NFR-002).
//!
//! A click on an option row records it as *that question's* selection, and a
//! click on a row the reader has already selected submits it as the answer, so
//! a double click answers in one gesture without reaching for Select. The
//! selection is keyed by `(session_id, request_id)`, so a double click answers
//! only the request whose widget it was made in, and a widget drawn beside it
//! keeps its own selection.
//!
//! The resolved default the widget is seeded with is highlighted but not
//! chosen, so a first click on the marked row only selects it.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{ANSWER_LABEL, QuestionChoice, SELECT_OPTION};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The focused session's id.
const SESSION: &str = "session-double-click";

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

/// A harness that draws the transcript and, as the shell does, applies its
/// actions afterwards, so a click's answer reaches app-core.
fn routed_harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 900.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
                state.view.apply_actions(ui.ctx(), &mut state.app);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// A pending question for [`SESSION`]: `id`, its text and its options.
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

/// An app whose focused session is [`SESSION`] with nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// A real double click on the row at `pos`: two press/release pairs, one frame
/// apart, which is inside egui's double-click delay.
fn double_click(harness: &mut Harness<'static, State>, pos: egui::Pos2) {
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.step();
    }
    harness.run();
}

/// Let the pending questions' answer delay elapse so their controls can answer
/// them (spec `userquestion` FR-018), then draw another frame.
///
/// The first frame stamps each question as drawn; the next one reads that stamp
/// against the advanced clock. Nothing sleeps.
fn wait_answerable(harness: &mut Harness<'static, State>) {
    harness.run();
    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
}

/// Every `(session_id, request_id, response)` published so far.
fn answers(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            session_id,
            request_id,
            response,
            ..
        } = event
        {
            out.push((session_id, request_id, response));
        }
    }
    out
}

#[tokio::test]
async fn test_clicking_an_unselected_row_only_selects_it() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // The row is not this question's selection yet, so the click chooses it
    // and answers nothing (FR-010).
    harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "a first click on an unchosen row selects, never answers"
    );

    // The click did move this question's selection.
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("Select reports the clicked row");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(action.choice, QuestionChoice::Answer("jest".to_string()));
}

#[tokio::test]
async fn test_clicking_the_selected_row_again_submits_the_answer() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .click();
    harness.run();
    assert_eq!(harness.state_mut().view.take_question_action(), None);

    // The same row again, now that it is this question's selection, submits
    // it (FR-010).
    harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the second click submits the row");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(action.choice, QuestionChoice::Answer("jest".to_string()));
    // The widget reports one action, not two.
    assert_eq!(harness.state_mut().view.take_question_action(), None);
}

#[tokio::test]
async fn test_a_double_click_on_an_option_row_submits_it() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Two clicks inside egui's double-click delay, the gesture a reader makes
    // (FR-010).
    let pos = harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .rect()
        .center();
    double_click(&mut harness, pos);

    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the double click answers");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(action.choice, QuestionChoice::Answer("jest".to_string()));
}

#[tokio::test]
async fn test_clicking_the_marked_default_once_only_selects_it() {
    let mut app = app();
    // The first option is the resolved default, so the widget starts with it
    // highlighted even though the reader has chosen nothing (FR-024).
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness
        .get_by_role_and_label(Role::ListItem, "pytest")
        .click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "a click aimed at the marked row must not answer the question"
    );

    // A second click on it is the reader's choice, so it submits.
    harness
        .get_by_role_and_label(Role::ListItem, "pytest")
        .click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the second click submits the marked row");
    assert_eq!(action.choice, QuestionChoice::Answer("pytest".to_string()));
}

#[tokio::test]
async fn test_clicking_the_answer_field_twice_answers_nothing() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    harness.run();

    // A free-text question has no option row to click, so clicking its answer
    // field twice only focuses it (FR-009 submits, not a click).
    harness.get_by_label(ANSWER_LABEL).click();
    harness.run();
    harness.get_by_label(ANSWER_LABEL).click();
    harness.run();
    assert_eq!(harness.state_mut().view.take_question_action(), None);
}

#[tokio::test]
async fn test_a_double_click_answers_its_own_request_only() {
    let mut app = app();
    app.session.questions = vec![
        question("q-1", "First question?", &["one", "two"]),
        question("q-2", "Second question?", &["three", "four"]),
    ];
    let mut harness = harness(app);
    wait_answerable(&mut harness);
    assert_eq!(harness.state().view.question_count(), 2);

    // Double-click a row in the *second* widget: the answer must be that
    // widget's own request, never whichever question is first in the list
    // (FR-026), and the first widget's selection must not move (FR-003).
    let pos = harness
        .get_by_role_and_label(Role::ListItem, "four")
        .rect()
        .center();
    double_click(&mut harness, pos);
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the double click answers");
    assert_eq!(action.request_id, "q-2");
    assert_eq!(action.choice, QuestionChoice::Answer("four".to_string()));

    // The first question still answers with its own seeded default, so the
    // second widget's click never became the first's selection.
    let selects: Vec<_> = harness.query_all_by_label(SELECT_OPTION).collect();
    assert_eq!(selects.len(), 2, "both questions are still pending");
    selects[0].click();
    harness.run();
    let first = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the first question still answers for itself");
    assert_eq!(first.request_id, "q-1");
    assert_eq!(first.choice, QuestionChoice::Answer("one".to_string()));
}

#[tokio::test]
async fn test_a_double_click_publishes_one_answer_for_its_own_request() {
    let mut app = app();
    app.session.questions = vec![
        question("q-1", "First question?", &["one", "two"]),
        question("q-2", "Second question?", &["three", "four"]),
    ];
    let mut bus = app.event_bus.subscribe();
    let mut harness = routed_harness(app);
    wait_answerable(&mut harness);

    let pos = harness
        .get_by_role_and_label(Role::ListItem, "four")
        .rect()
        .center();
    double_click(&mut harness, pos);

    // Exactly one answer, published for the request the widget belonged to.
    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-2".to_string(), "four".to_string())],
        "a double click answers once, for its own request (FR-007, FR-026)"
    );
    let state = harness.state();
    assert_eq!(
        state
            .app
            .session
            .questions
            .iter()
            .map(|q| q.id().to_string())
            .collect::<Vec<_>>(),
        vec!["q-1".to_string()],
        "the other question is untouched"
    );
    assert_eq!(
        state
            .app
            .session
            .settled_question("q-2")
            .map(|r| r.response.clone()),
        Some("four".to_string())
    );
    assert!(
        answers(&mut bus).is_empty(),
        "nothing else is published once the request has settled"
    );
}

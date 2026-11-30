//! Tests that a question widget and its settled record belong to the session
//! that asked it, on the render side (spec `userquestion` FR-013, FR-017,
//! FR-025, FR-026, NFR-002).
//!
//! A parked session's question is drawn nowhere while another session is
//! focused, and focusing the asking session reveals it with its **own** request
//! id: its widget state is keyed by `(session_id, request_id)`, so two sessions
//! holding a question with the same request id keep separate selections, drafts
//! and records, and an answer made from the revealed widget is published for
//! the session that asked it.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{DISMISS, SELECT_OPTION};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The focused session's id.
const FOCUSED: &str = "session-confine-focused";

/// The parked session's id.
const PARKED: &str = "session-confine-parked";

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 900 points that draws the transcript and, as the shell
/// does, applies its actions afterwards so an answer reaches app-core.
fn harness(app: App) -> Harness<'static, State> {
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

/// An app whose focused session is [`FOCUSED`] with nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(FOCUSED.to_string());
    app
}

/// A pending question for `session`: `id`, its text and its options (free text
/// when empty).
fn question_in(session: &str, id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: session.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// A view for `session` holding `questions`, parked as the most recently
/// focused background session.
fn park(app: &mut App, session: &str, questions: Vec<PendingQuestion>) {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(session.to_string());
    view.questions = questions;
    app.background.insert_front(view);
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

#[tokio::test]
async fn test_focusing_the_asking_session_reveals_its_widget() {
    // The focused session asks nothing; the parked one does. Switching focus is
    // what brings its widget into view, with its own request id (FR-013).
    let mut app = app();
    park(
        &mut app,
        PARKED,
        vec![question_in(PARKED, "q-parked", "There?", &["x", "y"])],
    );
    let mut harness = harness(app);
    harness.run();
    assert_eq!(
        harness.state().view.question_count(),
        0,
        "a parked session's question is not drawn here (FR-025)"
    );
    assert!(harness.query_by_label_contains("There?").is_none());

    harness
        .state_mut()
        .app
        .switch_to_session(PARKED)
        .expect("focus the parked session");
    harness.run();

    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-parked"]
    );
    harness.get_by_label_contains("There?");
    harness.get_by_role_and_label(Role::ListItem, "x");
    // And the session that was focused before holds nothing to draw.
    assert_eq!(
        harness.state().app.session.session_id.as_deref(),
        Some(PARKED)
    );
}

#[tokio::test]
async fn test_two_sessions_holding_the_same_request_id_keep_their_own_widget_state() {
    // Both sessions ask with request id `q-1`. The widget's selection is keyed
    // by `(session_id, request_id)`, so switching focus shows the second
    // session's question from its own default rather than the first's choice,
    // and switching back keeps the first's (FR-003, NFR-002).
    let mut app = app();
    app.session.questions.push(question_in(
        FOCUSED,
        "q-1",
        "Which here?",
        &["alpha", "beta"],
    ));
    park(
        &mut app,
        PARKED,
        vec![question_in(
            PARKED,
            "q-1",
            "Which there?",
            &["gamma", "delta"],
        )],
    );
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Choose the second option of the focused session's widget.
    harness
        .get_by_role_and_label(Role::ListItem, "beta")
        .click();
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::ListItem, "gamma")
            .is_none(),
        "the parked session's options are not drawn while it is not focused"
    );

    // Focus the parked session: its own widget starts on its own default, so
    // the other session's choice did not leak into it.
    harness
        .state_mut()
        .app
        .switch_to_session(PARKED)
        .expect("focus the parked session");
    harness.run();
    harness.get_by_label_contains("Which there?");
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ListItem, "gamma")
            .accesskit_node()
            .is_selected(),
        Some(true),
        "the parked session's own default is its selection"
    );
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ListItem, "delta")
            .accesskit_node()
            .is_selected(),
        Some(false)
    );

    // Back to the first session: its choice is still its own.
    harness
        .state_mut()
        .app
        .switch_to_session(FOCUSED)
        .expect("focus the first session again");
    harness.run();
    harness.get_by_label_contains("Which here?");
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ListItem, "beta")
            .accesskit_node()
            .is_selected(),
        Some(true),
        "the first session's choice survived the round trip"
    );
}

#[tokio::test]
async fn test_answering_the_revealed_widget_publishes_for_its_own_session() {
    // The question belongs to the session that asked it, so an answer made in
    // its widget is published with that session's id - never the id of the
    // session that happened to be focused when the question arrived (FR-026).
    let mut app = app();
    park(
        &mut app,
        PARKED,
        vec![question_in(PARKED, "q-parked", "Proceed?", &["go", "stop"])],
    );
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    harness.run();
    harness
        .state_mut()
        .app
        .switch_to_session(PARKED)
        .expect("focus the parked session");
    wait_answerable(&mut harness);

    harness.get_by_label(SELECT_OPTION).click();
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![(PARKED.to_string(), "q-parked".to_string(), "go".to_string())],
        "the answer names the asking session and its request"
    );
    let parked = harness.state().app.session.settled_question("q-parked");
    assert_eq!(parked.map(|r| r.outcome), Some(QuestionOutcome::Answered));
    harness.run();
    harness.get_by_label_contains("Answer: go");
}

#[tokio::test]
async fn test_a_settled_record_is_drawn_only_in_the_session_that_kept_it() {
    // A record belongs to its own session's transcript. While another session
    // is focused it is not drawn, and focusing the session that kept it shows
    // exactly one record with no widget beside it (FR-005, FR-025, FR-030).
    let mut app = app();
    let pending = question_in(PARKED, "q-parked", "Settled there?", &["a"]);
    let record = codemason_app_core::app::SettledQuestion::new(
        &pending,
        "a".to_string(),
        QuestionOutcome::Answered,
    );
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(PARKED.to_string());
    view.settle_question(record);
    app.background.insert_front(view);
    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.settled_question_count(),
        0,
        "another session's record is not drawn here"
    );
    assert!(harness.query_by_label_contains("Settled there?").is_none());

    harness
        .state_mut()
        .app
        .switch_to_session(PARKED)
        .expect("focus the session that kept the record");
    harness.run();

    assert_eq!(
        harness.state().view.settled_question_request_ids(),
        vec!["q-parked"]
    );
    assert_eq!(
        harness.state().view.question_count(),
        0,
        "the settled record is not drawn as a pending widget too"
    );
    harness.get_by_label_contains("Answer: a");
    assert!(
        harness.query_by_label(DISMISS).is_none(),
        "a settled record offers nothing to answer with"
    );
}

#[tokio::test]
async fn test_redrawing_the_widget_keeps_one_entry_and_answers_nothing() {
    // Rendering is idempotent: drawing the same pending question again adds no
    // second entry, no second set of controls and no action, so a frame that
    // repaints for an unrelated reason cannot answer or duplicate a question
    // (FR-007, NFR-005).
    let mut app = app();
    app.session.questions.push(question_in(
        FOCUSED,
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
    ));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let mut bus = harness.state().app.event_bus.subscribe();
    for _ in 0..3 {
        harness.run();
    }

    let state = harness.state();
    assert_eq!(
        state.view.question_count(),
        1,
        "one widget, not one per frame"
    );
    assert_eq!(
        state.view.question_request_ids(),
        vec!["q-1"],
        "the entry keeps its own request id"
    );
    assert_eq!(
        harness.query_all_by_label(SELECT_OPTION).count(),
        1,
        "one Select control for one question"
    );
    assert_eq!(
        harness.query_all_by_label("pytest").count(),
        1,
        "one row per option, drawn once"
    );
    assert!(
        answers(&mut bus).is_empty(),
        "drawing a widget never answers it"
    );
    assert_eq!(
        state.app.session.questions.len(),
        1,
        "the question is still pending"
    );
}

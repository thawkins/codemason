//! Tests for the widget's free-text answer field: masking a credential
//! (spec `userquestion` FR-021) and Enter in the field as the answer (FR-023).
//!
//! A question carrying `secret` is the sudo askpass prompt. Three things must
//! hold at once, and each is asserted here:
//!
//! - the widget masks the typed answer, so the password is never painted and
//!   never reported as the field's value;
//! - the waiting caller still receives the password it asked for, because the
//!   published `QuestionAnswered` carries the text it must write to the
//!   response file;
//! - the settled record keeps no text at all, so the transcript shows only
//!   that the question was answered.
//!
//! Enter in the answer field answers the question it belongs to, so a reader
//! already typing never has to reach for the mouse. It is the question's own
//! press: it obeys the answer delay and the emptiness rule Submit does, and it
//! adds no window-wide chord.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{App, PendingQuestion, QuestionOutcome, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{ANSWER_LABEL, SECRET_ANSWER_PLACEHOLDER, SUBMIT};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The focused session's id.
const SESSION: &str = "session-secret-answer";

/// The credential typed into the widget in every test; the middle of it must
/// never be drawn, and it must never survive into the settled record.
const PASSWORD: &str = "hunter2";

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 900 points that draws the transcript and, as the shell
/// does, applies its actions afterwards so an answer is published.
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

/// An app whose focused session is [`SESSION`] with nothing pending, with its clock
/// frozen: the answer delay must not elapse while a slow machine draws.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    // The answer delay passes only when a test says so: on a busy machine the
    // frames alone can take longer than it.
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    app
}

/// A pending question for the focused session: `id`, its question text, its
/// options (free text when empty) and whether its answer is a credential.
fn question(id: &str, text: &str, options: &[&str], secret: bool) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: SESSION.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret,
    })
}

/// The askpass prompt: a secret free-text question with no options.
fn askpass(id: &str) -> PendingQuestion {
    question(id, "A command is requesting sudo credentials.", &[], true)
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

/// Every `(request_id, response, secret)` published so far.
fn answers(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            request_id,
            response,
            secret,
            ..
        } = event
        {
            out.push((request_id, response, secret));
        }
    }
    out
}

/// Assert no accessibility node carries `secret`, neither as a label nor as a
/// value (FR-021).
fn assert_never_drawn(harness: &Harness<'static, State>) {
    assert!(
        harness.query_by_label_contains(PASSWORD).is_none(),
        "the credential must never be drawn"
    );
    let values: Vec<String> = harness
        .query_all_by_role(Role::PasswordInput)
        .chain(harness.query_all_by_role(Role::TextInput))
        .filter_map(|node| node.value())
        .collect();
    assert!(
        values.iter().all(|value| !value.contains(PASSWORD)),
        "no field may report the credential: {values:?}"
    );
}

#[tokio::test]
async fn test_a_secret_question_masks_the_password_it_holds() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    harness.run();

    // The masked editor, not a plain text field (FR-021).
    let field = harness.get_by_role_and_label(Role::PasswordInput, ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();

    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, ANSWER_LABEL)
            .is_some(),
        "the credential keeps the masked editor"
    );
    assert_never_drawn(&harness);
}

#[tokio::test]
async fn test_answering_a_secret_question_still_gives_the_caller_the_password() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    harness.get_by_label(SUBMIT).click();
    harness.run();

    // The askpass helper writes what it is given to its response file, so the
    // published answer is the password itself; masking is a rendering rule, not
    // a change to the answer (FR-021).
    assert_eq!(
        answers(&mut bus),
        vec![("askpass-1".to_string(), PASSWORD.to_string(), true)],
        "the waiting caller receives the credential, flagged secret"
    );
    assert!(harness.state().app.session.questions.is_empty());
}

#[tokio::test]
async fn test_the_settled_record_of_a_secret_answer_shows_only_that_it_was_answered() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    harness.get_by_label(SUBMIT).click();
    harness.run();
    // The widget gives way to the record on the following frame (FR-030).
    harness.run();

    let state = harness.state();
    let record = state
        .app
        .session
        .settled_question("askpass-1")
        .expect("settled record");
    assert!(record.secret);
    assert_eq!(
        record.response, "",
        "the record keeps no text for a credential (FR-021)"
    );
    assert_eq!(record.outcome, QuestionOutcome::Answered);

    // What the reader sees is the fact that it was answered, never the
    // credential.
    harness.get_by_label_contains(SECRET_ANSWER_PLACEHOLDER);
    assert_eq!(harness.state().view.settled_question_count(), 1);
    assert_never_drawn(&harness);
}

#[tokio::test]
async fn test_a_secret_prompt_never_shows_the_password_in_the_log() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    harness.get_by_label(SUBMIT).click();
    harness.run();
    harness.run();

    // The answer path logs the question and never its text, so the log window
    // a reader can open shows no credential either (FR-021).
    let leaked: Vec<String> = harness
        .state()
        .app
        .log_entries
        .iter()
        .filter(|entry| entry.message.contains(PASSWORD))
        .map(|entry| entry.message.clone())
        .collect();
    assert!(
        leaked.is_empty(),
        "the log carries the credential: {leaked:?}"
    );
}

#[tokio::test]
async fn test_enter_in_the_answer_field_answers_the_question() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[], false));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text("  route-demo  ");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();

    // The same answer Submit sends: the trimmed draft (FR-023).
    assert_eq!(
        answers(&mut bus),
        vec![("q-1".to_string(), "route-demo".to_string(), false)],
        "Enter in the field answers the question it belongs to"
    );
    assert!(harness.state().app.session.questions.is_empty());
}

#[tokio::test]
async fn test_enter_in_a_secret_field_answers_with_the_password() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_role_and_label(Role::PasswordInput, ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![("askpass-1".to_string(), PASSWORD.to_string(), true)],
        "a masked field's Enter sends the credential to its caller"
    );
}

#[tokio::test]
async fn test_enter_in_the_field_answers_nothing_before_the_delay() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[], false));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    // The first frame only stamps the question as drawn, so its answer delay
    // is still running (FR-018).
    harness.run();

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text("too-early");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();

    assert!(
        answers(&mut bus).is_empty(),
        "an Enter aimed at a question that has just appeared answers nothing"
    );
    assert_eq!(
        harness.state().app.session.questions.len(),
        1,
        "the question is still pending"
    );
}

#[tokio::test]
async fn test_enter_on_an_empty_draft_answers_nothing() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[], false));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();

    assert!(
        answers(&mut bus).is_empty(),
        "there is nothing to answer with, as Submit's own empty-draft rule says"
    );
    assert_eq!(harness.state().app.session.questions.len(), 1);
}

/// What the askpass question still holds in egui memory: its draft, and
/// whether its answer editor's state is stored.
fn held(harness: &Harness<'static, State>) -> (Option<String>, bool) {
    codemason_gui::panels::question_widget::held_state_for_test(&harness.ctx, SESSION, "askpass-1")
}

#[tokio::test]
async fn test_an_answered_secret_question_leaves_no_draft_in_memory() {
    // Deep-refactor audit 2026-12-05, GU-02: the typed credential and the
    // editor's undo snapshots stayed in egui memory for the process's life.
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    wait_answerable(&mut harness);
    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    assert_eq!(held(&harness).0.as_deref(), Some(PASSWORD), "typed");

    harness.get_by_label(SUBMIT).click();
    harness.run();

    assert_eq!(held(&harness), (None, false), "nothing of it is kept");
}

#[tokio::test]
async fn test_a_secret_question_settled_elsewhere_leaves_no_draft_in_memory() {
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    harness.run();
    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    assert!(held(&harness).1, "the editor holds its state while typing");

    // Another surface answers it; the transcript draws its settled record.
    assert!(
        harness
            .state_mut()
            .app
            .settle_externally_answered_question("askpass-1", "")
    );
    harness.run();

    assert_eq!(held(&harness), (None, false), "nothing of it is kept");
}

#[tokio::test]
async fn test_a_secret_question_that_ends_undrawn_leaves_no_draft_in_memory() {
    // The #180 review: cleanup tied to drawing the settled card missed a
    // question that ends while its card is off-screen or its session parked.
    // Here it leaves the pending list and nothing is drawn in its place.
    let mut app = app();
    app.session.questions.push(askpass("askpass-1"));
    let mut harness = harness(app);
    harness.run();
    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text(PASSWORD);
    harness.run();
    assert_eq!(held(&harness).0.as_deref(), Some(PASSWORD), "typed");

    harness.state_mut().app.session.questions.clear();
    harness.run();

    assert_eq!(held(&harness), (None, false), "nothing of it is kept");
}

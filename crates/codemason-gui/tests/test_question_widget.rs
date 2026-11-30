//! Tests for the inline question widget renderer (spec `userquestion`
//! FR-002, FR-003, FR-006, FR-019).
//!
//! The widget is drawn from `codemason_gui::material` inside the transcript:
//! an outlined card carrying the question, one selectable row per option (or
//! an answer field), the Select/Submit and Dismiss controls, the default
//! option's marker and, for a timed question, a countdown naming what the
//! settlement will be. Each question keeps its own selection and draft, keyed
//! by `(session_id, request_id)`, so two pending questions drawn at once
//! cannot read each other's state.
//!
//! Answering through the widget is T-013's work; these tests assert on what
//! the widget draws and reports.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{
    AGENT_WAITING_LABEL, ANSWER_LABEL, DEFAULT_MARK, DISMISS, DISMISSAL_WORD, OPTIONS_LABEL,
    QuestionChoice, SELECT_OPTION, SUBMIT, countdown_text,
};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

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
        session_id: "s1".to_string(),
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
async fn test_widget_shows_the_question_its_options_and_controls() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();

    // The question, its kicker line and both option rows are drawn.
    harness.get_by_label_contains("Which framework?");
    harness.get_by_label_contains(AGENT_WAITING_LABEL);
    let options = harness
        .query_by_role_and_label(Role::List, OPTIONS_LABEL)
        .expect("the options are a Material list");
    assert!(options.rect().width() > 0.0);
    for option in ["pytest", "jest"] {
        harness.get_by_role_and_label(Role::ListItem, option);
    }
    // The two controls the widget offers.
    harness.get_by_label(SELECT_OPTION);
    harness.get_by_label(DISMISS);
    // A free-text answer field's label is not drawn for an option question.
    assert!(harness.query_by_label(ANSWER_LABEL).is_none());
}

#[tokio::test]
async fn test_widget_marks_the_resolved_default_option() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "Which colour?", &["red", "green", "blue"]));
    let mut harness = harness(app);
    harness.run();

    // The first option is the resolved default (no index given), so it is the
    // selected row and carries the marker.
    let selected = harness.get_by_role_and_label(Role::ListItem, "red");
    assert_eq!(selected.accesskit_node().is_selected(), Some(true));
    assert_eq!(
        selected.accesskit_node().description().as_deref(),
        Some(DEFAULT_MARK),
        "the default option is marked"
    );
    for other in ["green", "blue"] {
        let row = harness.get_by_role_and_label(Role::ListItem, other);
        assert_ne!(row.accesskit_node().is_selected(), Some(true), "{other}");
        assert!(
            row.accesskit_node().description().is_none(),
            "{other} is not marked"
        );
    }
}

#[tokio::test]
async fn test_widget_clicks_an_option_and_then_select_reports_the_answer() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Clicking a row moves this question's own selection (FR-010).
    harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "selecting a row answers nothing"
    );

    // Select reports the highlighted option.
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("Select reports the answer");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(action.choice, QuestionChoice::Answer("jest".to_string()));
    // The view reports only once.
    assert_eq!(harness.state_mut().view.take_question_action(), None);
}

#[tokio::test]
async fn test_widget_dismiss_reports_a_dismissal() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(DISMISS).click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("Dismiss reports the dismissal");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(action.choice, QuestionChoice::Dismiss);
}

#[tokio::test]
async fn test_widget_draws_one_answer_field_for_a_free_text_question() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    harness.run();

    // One answer field, and no option list beside it.
    assert_eq!(
        harness.query_all_by_label(ANSWER_LABEL).count(),
        1,
        "one answer field"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::List, OPTIONS_LABEL)
            .is_none(),
        "a free-text question has no option list"
    );
    harness.get_by_label(SUBMIT);
    harness.get_by_label(DISMISS);
}

#[tokio::test]
async fn test_widget_free_text_submit_reports_the_trimmed_draft() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text("  inline-widget-demo  ");
    harness.run();

    harness.get_by_label(SUBMIT).click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("Submit reports the answer");
    assert_eq!(
        action.choice,
        QuestionChoice::Answer("inline-widget-demo".to_string()),
        "the draft is answered trimmed"
    );
}

#[tokio::test]
async fn test_widget_submit_answers_nothing_while_the_draft_is_empty() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(SUBMIT).click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "an empty draft is not an answer"
    );
}

#[tokio::test]
async fn test_widget_submit_answers_nothing_while_the_draft_is_only_whitespace() {
    // Migrated from the retired free-text dialog (NFR-005), which asserted that
    // a whitespace-only answer submits nothing and leaves the question pending:
    // the draft is trimmed before it is sent, so spaces alone are no answer.
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text("   ");
    harness.run();

    harness.get_by_label(SUBMIT).click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "whitespace alone is not an answer"
    );
    assert_eq!(
        harness.state().app.session.questions.len(),
        1,
        "the question stays pending until there is something to send"
    );
}

#[tokio::test]
async fn test_widget_masks_a_secret_question_answer() {
    let mut app = support::make_app();
    let mut pending = question("q-1", "Token?", &[]);
    pending.request.secret = true;
    app.session.questions.push(pending);
    let mut harness = harness(app);
    harness.run();

    // The password editor reports its role and never its text (FR-021).
    let field = harness.get_by_role_and_label(Role::PasswordInput, ANSWER_LABEL);
    field.focus();
    field.type_text("s3cret");
    harness.run();
    let value = harness
        .get_by_role_and_label(Role::PasswordInput, ANSWER_LABEL)
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert!(!value.contains("s3cret"), "the field never reports it");
}

#[tokio::test]
async fn test_two_pending_questions_keep_their_own_selection_and_draft() {
    let mut app = support::make_app();
    app.session.questions = vec![
        question("q-1", "First question?", &["one", "two"]),
        question("q-2", "Second question?", &["three", "four"]),
    ];
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Selecting in the second question must not move the first's selection.
    let second_rows: Vec<_> = harness.query_all_by_label("four").collect();
    assert_eq!(second_rows.len(), 1, "one row per question's own option");
    second_rows[0].click();
    harness.run();

    // Each question's Select reports its own answer, attributed to its own
    // request (FR-003, FR-026).
    let selects: Vec<_> = harness.query_all_by_label(SELECT_OPTION).collect();
    assert_eq!(selects.len(), 2, "one Select per pending question");
    selects[0].click();
    harness.run();
    let first = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the first question's Select reports");
    assert_eq!(first.request_id, "q-1");
    assert_eq!(
        first.choice,
        QuestionChoice::Answer("one".to_string()),
        "the second question's click did not move the first's selection"
    );

    let selects: Vec<_> = harness.query_all_by_label(SELECT_OPTION).collect();
    selects[1].click();
    harness.run();
    let second = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the second question's Select reports");
    assert_eq!(second.request_id, "q-2");
    assert_eq!(second.choice, QuestionChoice::Answer("four".to_string()));
}

#[tokio::test]
async fn test_two_free_text_questions_keep_their_own_draft() {
    let mut app = support::make_app();
    app.session.questions = vec![
        question("q-1", "First name?", &[]),
        question("q-2", "Second name?", &[]),
    ];
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let fields: Vec<_> = harness.query_all_by_label(ANSWER_LABEL).collect();
    assert_eq!(fields.len(), 2, "one answer field per question");
    // Typing into the second field leaves the first's draft empty, so its
    // Submit reports nothing (FR-003).
    fields[1].focus();
    fields[1].type_text("second");
    harness.run();

    let submits: Vec<_> = harness.query_all_by_label(SUBMIT).collect();
    assert_eq!(submits.len(), 2, "one Submit per question");
    submits[0].click();
    harness.run();
    assert_eq!(
        harness.state_mut().view.take_question_action(),
        None,
        "the first question's draft is still empty"
    );

    let submits: Vec<_> = harness.query_all_by_label(SUBMIT).collect();
    submits[1].click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("the second question's Submit reports");
    assert_eq!(action.request_id, "q-2");
    assert_eq!(action.choice, QuestionChoice::Answer("second".to_string()));
}

#[tokio::test]
async fn test_widget_shows_a_countdown_named_for_the_default_option() {
    let mut app = support::make_app();
    // A deadline two minutes out: the widget names where the settlement goes.
    let deadline = codemason_app_core::text_utils::now_unix_ms() + 120_000;
    app.session.questions.push(question_at(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        Some(deadline),
    ));
    let mut harness = harness(app);
    harness.run();

    let countdown = countdown_text(deadline, deadline - 119_000, Some("pytest"));
    assert_eq!(countdown, "(1:59 to pytest)");
    harness.get_by_label_contains("to pytest");
}

#[tokio::test]
async fn test_widget_shows_a_countdown_named_for_a_dismissal() {
    let mut app = support::make_app();
    let deadline = codemason_app_core::text_utils::now_unix_ms() + 120_000;
    app.session
        .questions
        .push(question_at("q-1", "What name?", &[], Some(deadline)));
    let mut harness = harness(app);
    harness.run();

    // A question with no options settles as a dismissal, and the countdown
    // says so rather than naming a default it has not got (FR-019, FR-028).
    assert_eq!(
        countdown_text(deadline, deadline - 119_000, None),
        format!("(1:59 to {DISMISSAL_WORD})")
    );
    harness.get_by_label_contains(&format!("to {DISMISSAL_WORD}"));
}

#[test]
fn test_countdown_text_says_what_a_due_question_is_doing() {
    assert_eq!(
        countdown_text(1_000, 2_000, Some("jest")),
        "(auto-answering jest...)"
    );
    assert_eq!(
        countdown_text(1_000, 2_000, None),
        format!("(auto-answering {DISMISSAL_WORD}...)")
    );
    assert_eq!(countdown_text(120_000, 0, Some("jest")), "(2:00 to jest)");
}

#[tokio::test]
async fn test_widget_keeps_its_height_while_the_question_stays_pending() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();
    let settled = harness.state().view.question_heights();
    assert_eq!(settled.len(), 1);

    harness.run();
    assert_eq!(harness.state().view.question_heights(), settled);
}

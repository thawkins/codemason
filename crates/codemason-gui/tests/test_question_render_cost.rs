//! Tests that question-widget render cost stays bounded by the focused
//! session (spec `userquestion` NFR-001).
//!
//! The transcript pays question cost only for the focused session's pending
//! questions: an idle frame with no pending question builds no question entry
//! and re-renders nothing, and a background session's questions are never
//! built, laid out or drawn here. The transcript also stays virtualised, so
//! the number of questions in the focused list - not the length of the
//! transcript - is what a frame pays for.
//!
//! The assertions read the view's own counters ([`MessagesView::question_count`],
//! [`MessagesView::layout_count`], [`MessagesView::render_count`]) rather than
//! timing the frame, so they are deterministic.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest, SessionView};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 600 points that draws only the transcript.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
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

/// A pending question for the focused session: `id`, its question text and
/// its options (free text when empty).
fn question(id: &str, text: &str) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        question: text.to_string(),
        options: vec!["pytest".to_string(), "jest".to_string()],
        default_index: Some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// A background session `id` holding `count` pending questions of its own.
fn background_session(app: &App, id: &str, count: usize) -> SessionView {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(id.to_string());
    view.questions = (0..count)
        .map(|i| question(&format!("{id}-q{i}"), &format!("Question {i} of {id}?")))
        .collect();
    view
}

#[tokio::test]
async fn test_an_idle_frame_with_no_question_builds_no_question_entry() {
    let mut app = support::make_app();
    app.session.messages = (0..5)
        .map(|i| Message::assistant_text("s1", format!("message {i}")))
        .collect();
    let mut harness = harness(app);
    harness.run();

    // Nothing pending: no question entry, and every entry is a message.
    let idle_renders = harness.state().view.render_count();
    assert_eq!(harness.state().view.question_count(), 0);
    assert_eq!(harness.state().view.question_heights(), Vec::<f32>::new());
    assert_eq!(harness.state().view.message_heights().len(), 5);

    // An idle frame adds no work: no message is rendered again and no
    // question entry is built, so the cost of the question path is zero.
    harness.run();
    harness.run();
    assert_eq!(harness.state().view.render_count(), idle_renders);
    assert_eq!(harness.state().view.question_count(), 0);
}

#[tokio::test]
async fn test_a_background_question_adds_no_render_work_to_the_focused_transcript() {
    let mut app = support::make_app();
    app.session.messages = (0..30)
        .map(|i| Message::assistant_text("s1", format!("message {i}")))
        .collect();
    let mut harness = harness(app);
    // Two frames so every visible message is measured at this width; from
    // here the layout is stable, so a difference is the questions' doing.
    harness.run();
    harness.run();
    let laid_out_before = harness.state().view.layout_count();
    let rendered_before = harness.state().view.render_count();

    // Another session asks - several times - while this one stays focused.
    let parked = background_session(&harness.state().app, "s2", 3);
    harness.state_mut().app.background.insert_front(parked);
    harness.run();
    harness.run();

    assert_eq!(
        harness.state().view.question_count(),
        0,
        "a background session's questions must not be built here (NFR-001)"
    );
    assert_eq!(harness.state().view.question_heights(), Vec::<f32>::new());
    assert_eq!(
        harness.state().view.layout_count(),
        laid_out_before,
        "the focused transcript laid out extra entries for a background question"
    );
    assert_eq!(
        harness.state().view.render_count(),
        rendered_before,
        "a message was re-rendered for a background question"
    );
    assert!(
        harness
            .query_by_label_contains("Question 0 of s2?")
            .is_none(),
        "a background session's question must not be drawn in this transcript"
    );
}

#[tokio::test]
async fn test_the_widget_cost_is_the_focused_list_only() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "focused message")];
    // The focused session asks once; a background session asks three times.
    app.session
        .questions
        .push(question("q-focused", "Focused question?"));
    let parked = background_session(&app, "s2", 3);
    app.background.insert_front(parked);

    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.question_count(),
        1,
        "exactly the focused session's one question is built"
    );
    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-focused".to_string()]
    );
    harness.get_by_label_contains("Focused question?");
    assert!(
        harness
            .query_by_label_contains("Question 0 of s2?")
            .is_none()
    );
}

#[tokio::test]
async fn test_question_entries_do_not_defeat_the_transcript_virtualisation() {
    let mut app = support::make_app();
    app.session.messages = (0..2_000)
        .map(|i| Message::assistant_text("s1", format!("message {i}")))
        .collect();
    app.session
        .questions
        .push(question("q-1", "Which framework?"));
    app.session.questions.push(question("q-2", "Which runner?"));

    let mut harness = harness(app);
    harness.run();

    // The two questions are the only entries added beyond the messages, and
    // the frame lays out only what is on screen - questions included - so a
    // pending question never turns the transcript into a full pass.
    assert_eq!(harness.state().view.question_count(), 2);
    assert_eq!(
        harness.state().view.message_heights().len(),
        2_000,
        "the questions are not counted as messages"
    );
    let laid_out = harness.state().view.layout_count();
    assert!(
        laid_out <= 200,
        "laid out {laid_out} entries for a 2000-message transcript"
    );
}

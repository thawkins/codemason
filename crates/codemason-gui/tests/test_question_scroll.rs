//! Tests that a pending question's widget stays reachable when it lands
//! below the visible part of the transcript (spec `userquestion` FR-020).
//!
//! The transcript's own scroll-to-bottom control is the way to a widget that
//! arrived off-screen: the prompt's down-arrow button raises the request and
//! [`MessagesView::show_messages`] takes it. Two things are asserted:
//!
//! - a question arriving below the fold does not move the reader's scroll
//!   position;
//! - the control brings the whole widget into view, controls included, so it
//!   is answerable exactly where it is drawn.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::{MESSAGES_LABEL, MessagesView, scroll_to_bottom};
use codemason_gui::panels::question_widget::{DISMISS, OPTIONS_LABEL, SELECT_OPTION};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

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

/// A pending question of the focused session with options, so it draws the
/// option rows and the Select control these tests reach for.
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// A transcript far longer than the window: 300 one-line messages.
fn long_transcript(app: &mut App) {
    app.session.messages = (0..300)
        .map(|i| Message::assistant_text("s1", format!("message {i}")))
        .collect();
}

/// Ask the harness's app for `id`'s question, as an arriving request does: it
/// is anchored after the message the assistant asked it in, which is the last
/// one in the transcript and so below the fold of a long one (FR-013).
fn arrive(harness: &mut Harness<'static, State>) {
    let anchor = harness
        .state()
        .app
        .session
        .messages
        .last()
        .map(|m| m.id.clone());
    harness
        .state_mut()
        .app
        .session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]).anchored(anchor));
}

/// Scroll the transcript up to its start, the position TC-013 begins from.
fn scroll_to_top(harness: &mut Harness<'static, State>) {
    harness.hover_at(egui::pos2(400.0, 300.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Page,
        delta: egui::vec2(0.0, 100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    harness.get_by_label("message 0");
    assert!(
        harness.query_by_label_contains("message 299").is_none(),
        "the end of the transcript is out of view"
    );
}

/// The rectangle of the widget's whole card, from its question text.
fn widget_rect(harness: &Harness<'static, State>) -> egui::Rect {
    harness.get_by_label_contains("Which framework?").rect()
}

#[tokio::test]
async fn test_question_below_the_fold_does_not_move_the_reader() {
    let mut app = support::make_app();
    long_transcript(&mut app);
    let mut harness = harness(app);
    harness.run();
    scroll_to_top(&mut harness);
    let before = harness.state().view.first_visible_id().map(str::to_string);

    // The question arrives while the reader is at the top of a long
    // transcript: its widget lands below the fold.
    arrive(&mut harness);
    harness.run();

    // The widget is appended to the transcript, so it is drawn - just not
    // where the reader is looking.
    assert_eq!(harness.state().view.question_count(), 1);
    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-1".to_string()]
    );
    assert!(
        harness
            .query_by_label_contains("Which framework?")
            .is_none(),
        "the widget below the fold is not in view"
    );
    // The reader's position is where they left it: the arrival did not move
    // the view.
    assert_eq!(
        harness.state().view.first_visible_id().map(str::to_string),
        before,
        "the arrival moved the top of the transcript"
    );
    harness.get_by_label("message 0");
    assert!(
        harness.query_by_label_contains("message 299").is_none(),
        "the transcript was not scrolled to its end"
    );
}

#[tokio::test]
async fn test_scroll_to_bottom_brings_the_widget_into_view() {
    let mut app = support::make_app();
    long_transcript(&mut app);
    let mut harness = harness(app);
    harness.run();
    scroll_to_top(&mut harness);
    arrive(&mut harness);
    harness.run();
    assert!(
        harness
            .query_by_label_contains("Which framework?")
            .is_none()
    );

    // The reading position is recovered by the transcript's own
    // scroll-to-bottom control, whose action its button calls.
    scroll_to_bottom(&harness.ctx);
    harness.run();

    // Every part of the widget is inside the transcript - the question, its
    // option list and both action controls - so it is answerable where it is
    // drawn rather than clipped at the bottom edge.
    let transcript = harness
        .get_by_role_and_label(Role::Log, MESSAGES_LABEL)
        .rect();
    let widget = widget_rect(&harness);
    let options = harness.get_by_label(OPTIONS_LABEL).rect();
    let select = harness.get_by_label(SELECT_OPTION).rect();
    let dismiss = harness.get_by_label(DISMISS).rect();
    for (what, rect) in [
        ("question", widget),
        ("option list", options),
        ("Select", select),
        ("Dismiss", dismiss),
    ] {
        assert!(
            rect.bottom() <= transcript.bottom() + 0.5,
            "the {what} is below the transcript: {rect:?} {transcript:?}"
        );
        assert!(
            rect.top() >= transcript.top() - 0.5,
            "the {what} is above the transcript: {rect:?} {transcript:?}"
        );
    }
    // It is the end of the transcript that is showing, so the widget is at
    // the bottom rather than merely inside a tall viewport.
    assert!(
        harness.query_by_label("message 0").is_none(),
        "the start of the transcript is out of view again"
    );
}

#[tokio::test]
async fn test_control_reaches_the_last_of_several_queued_widgets() {
    let mut app = support::make_app();
    long_transcript(&mut app);
    let mut harness = harness(app);
    harness.run();
    scroll_to_top(&mut harness);

    // Two questions are queued while the reader is at the top: both widgets
    // land below the fold, anchored after the message the assistant asked them
    // in, and the later one is the further away.
    let anchor = harness
        .state()
        .app
        .session
        .messages
        .last()
        .map(|m| m.id.clone());
    for (id, text) in [
        ("q-1", "Which framework?"),
        ("q-2", "Which runner should I use?"),
    ] {
        harness
            .state_mut()
            .app
            .session
            .questions
            .push(question(id, text, &["pytest", "jest"]).anchored(anchor.clone()));
    }
    harness.run();
    assert_eq!(harness.state().view.question_count(), 2);
    assert!(
        harness
            .query_by_label_contains("Which runner should I use?")
            .is_none()
    );

    scroll_to_bottom(&harness.ctx);
    harness.run();

    // Both widgets are drawn (FR-022), and the control reaches the end of
    // the transcript, so the last one is fully in view.
    assert_eq!(harness.state().view.question_count(), 2);
    let transcript = harness
        .get_by_role_and_label(Role::Log, MESSAGES_LABEL)
        .rect();
    let last = harness
        .get_by_label_contains("Which runner should I use?")
        .rect();
    assert!(
        last.bottom() <= transcript.bottom() + 0.5,
        "{last:?} {transcript:?}"
    );
    assert!(
        last.top() >= transcript.top() - 0.5,
        "{last:?} {transcript:?}"
    );
    // Its own controls come with it, so the second question is answerable at
    // the end of the transcript too.
    let dismiss: Vec<egui::Rect> = harness
        .query_all_by_label(DISMISS)
        .map(|node| node.rect())
        .collect();
    assert_eq!(dismiss.len(), 2, "one Dismiss per queued widget");
    assert!(
        dismiss
            .iter()
            .all(|rect| rect.bottom() <= transcript.bottom() + 0.5),
        "{dismiss:?} {transcript:?}"
    );
}

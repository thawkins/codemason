//! Tests for the widget's "recommended" default marker (spec `userquestion`
//! FR-024).
//!
//! When the tool call names no explicit default and one option's text contains
//! the word "recommended", that option is the question's default: it is the row
//! the widget marks `(default)`, the row it seeds its selection with, the option
//! the countdown names, and the answer a timeout sends. Nothing here is a second
//! rule - the widget draws the resolved default app-core computed - so these
//! tests hold the whole path end to end: a request with no named default, the
//! transcript block it produces, and what the widget paints.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{
    DEFAULT_MARK, QuestionChoice, SELECT_OPTION, countdown_text,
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

/// A pending question whose call named no explicit default, so the
/// "recommended" rule decides.
///
/// `default_index: None` is what the tool publishes when the model omitted
/// `default`; before FR-024 was implemented the app resolved that straight to
/// the first option, whatever the option texts said.
fn unnamed_default(id: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        question: "Which test framework?".to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: None,
        expire_at_ms: None,
        secret: false,
    })
}

/// Let the pending question's answer delay elapse so its controls can answer it
/// (spec `userquestion` FR-018), then draw another frame.
fn wait_answerable(harness: &mut Harness<'static, State>) {
    harness.run();
    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
}

#[tokio::test]
async fn test_a_recommended_option_is_marked_when_no_default_was_named() {
    let mut app = support::make_app();
    app.session.questions.push(unnamed_default(
        "q-1",
        &["pytest", "jest (recommended)", "junit"],
    ));
    let mut harness = harness(app);
    harness.run();

    let marked = harness.get_by_role_and_label(Role::ListItem, "jest (recommended)");
    assert_eq!(
        marked.accesskit_node().description().as_deref(),
        Some(DEFAULT_MARK),
        "the recommended option carries the (default) marker"
    );
    assert_eq!(
        marked.accesskit_node().is_selected(),
        Some(true),
        "and it is the row the widget seeds its selection with"
    );
    for other in ["pytest", "junit"] {
        let row = harness.get_by_role_and_label(Role::ListItem, other);
        assert_ne!(row.accesskit_node().is_selected(), Some(true), "{other}");
        assert!(
            row.accesskit_node().description().is_none(),
            "{other} is not marked"
        );
    }
}

#[tokio::test]
async fn test_the_recommended_default_survives_into_the_block_the_widget_draws() {
    // The widget draws the block app-core resolved, so the marker can only be
    // right if the resolution happened before the block was built.
    let pending = unnamed_default("q-1", &["pytest", "jest (recommended)", "junit"]);
    let block = codemason_app_core::message_blocks::TranscriptBlock::question(&pending.request);
    let codemason_app_core::message_blocks::TranscriptBlock::Question {
        options,
        default_index,
        ..
    } = &block
    else {
        panic!("expected a pending question block, got {block:?}");
    };
    assert_eq!(
        options.get(default_index.unwrap_or(usize::MAX)),
        Some(&"jest (recommended)".to_string()),
        "the block's default is the recommended option, not the first one"
    );
}

#[tokio::test]
async fn test_a_named_default_still_beats_the_recommended_option() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-1".to_string(),
            session_id: "s1".to_string(),
            question: "Which test framework?".to_string(),
            options: vec![
                "pytest".to_string(),
                "jest (recommended)".to_string(),
                "junit".to_string(),
            ],
            // The call named `junit`, so `jest (recommended)` must not take over.
            default_index: Some(2),
            expire_at_ms: None,
            secret: false,
        }));
    let mut harness = harness(app);
    harness.run();

    let named = harness.get_by_role_and_label(Role::ListItem, "junit");
    assert_eq!(
        named.accesskit_node().description().as_deref(),
        Some(DEFAULT_MARK)
    );
    assert_eq!(named.accesskit_node().is_selected(), Some(true));
    let recommended = harness.get_by_role_and_label(Role::ListItem, "jest (recommended)");
    assert_ne!(recommended.accesskit_node().is_selected(), Some(true));
    assert!(recommended.accesskit_node().description().is_none());
}

#[tokio::test]
async fn test_without_a_recommended_option_the_first_row_is_the_default() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(unnamed_default("q-1", &["pytest", "jest", "junit"]));
    let mut harness = harness(app);
    harness.run();

    let first = harness.get_by_role_and_label(Role::ListItem, "pytest");
    assert_eq!(
        first.accesskit_node().description().as_deref(),
        Some(DEFAULT_MARK)
    );
    assert_eq!(first.accesskit_node().is_selected(), Some(true));
    for other in ["jest", "junit"] {
        let row = harness.get_by_role_and_label(Role::ListItem, other);
        assert!(row.accesskit_node().description().is_none(), "{other}");
    }
}

#[tokio::test]
async fn test_select_answers_with_the_recommended_option() {
    let mut app = support::make_app();
    app.session.questions.push(unnamed_default(
        "q-1",
        &["pytest", "jest (recommended)", "junit"],
    ));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // The reader answers without touching a row: the seeded selection is the
    // recommended option, so Select sends it.
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    let action = harness
        .state_mut()
        .view
        .take_question_action()
        .expect("Select reports the answer");
    assert_eq!(action.request_id, "q-1");
    assert_eq!(
        action.choice,
        QuestionChoice::Answer("jest (recommended)".to_string())
    );
}

#[test]
fn test_the_countdown_names_the_recommended_option() {
    // The countdown's target is the same resolved default, so a timed question
    // says which option it will answer with.
    let pending = unnamed_default("q-1", &["pytest", "jest (recommended)", "junit"]);
    let block = codemason_app_core::message_blocks::TranscriptBlock::question(&pending.request);
    let codemason_app_core::message_blocks::TranscriptBlock::Question {
        options,
        default_index,
        ..
    } = &block
    else {
        panic!("expected a pending question block, got {block:?}");
    };
    let settles_to = default_index.and_then(|index| options.get(index));
    assert_eq!(
        countdown_text(120_000, 1_000, settles_to.map(String::as_str)),
        "(1:59 to jest (recommended))"
    );
}

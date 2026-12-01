//! Tests for where in the transcript a question is anchored (spec
//! `userquestion` FR-013).
//!
//! `PendingQuestion::anchor` names the message the `AskUserQuestion` call was
//! made in, and a frontend draws the widget (and, once answered, the settled
//! record) directly after that message. An anchor is only the point of the call
//! if the message actually ends at the call: a turn that carries on after the
//! answer would otherwise grow the anchored message past the record, leaving
//! the record drawn below the continuation instead of at the call.
//!
//! So the message carrying the call is closed when the question is asked, and
//! the reply that follows the answer starts a new message. These tests drive
//! real events and assert on the resulting messages.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::app::{App, SessionView};

/// The focused session's id.
const SESSION: &str = "session-anchor";

/// The parked (background) session's id.
const PARKED: &str = "session-anchor-parked";

/// An app whose focused session is [`SESSION`] with nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// The assistant text of `message`, concatenated over its Text parts.
fn text_of(message: &Message) -> String {
    message
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The `AskUserQuestion` call ids recorded in `view`'s transcript.
fn asking_calls(view: &SessionView) -> Vec<String> {
    view.messages
        .iter()
        .flat_map(|message| message.parts.iter())
        .filter_map(|part| match part {
            MessagePart::ToolCall { tool, call_id, .. } if tool == "AskUserQuestion" => {
                Some(call_id.clone())
            }
            _ => None,
        })
        .collect()
}

/// Drive one turn in `session` up to the point where the agent asks question
/// `request_id`: the message starts, the preamble streams, the
/// `AskUserQuestion` call starts, the question is requested and the call ends.
async fn ask_question(app: &mut App, session: &str, request_id: &str, call_id: &str) {
    for event in [
        Event::MessageStart {
            session_id: session.to_string(),
            message_id: format!("{session}-turn"),
        },
        Event::TextDelta {
            session_id: session.to_string(),
            text: "Before the question.".to_string(),
        },
        Event::ToolCallStart {
            session_id: session.to_string(),
            call_id: call_id.to_string(),
            tool: "AskUserQuestion".to_string(),
        },
        Event::QuestionRequested {
            session_id: session.to_string(),
            request_id: request_id.to_string(),
            question: "Which framework?".to_string(),
            options: vec!["pytest".to_string(), "jest".to_string()],
            default_index: Some(0),
            secret: false,
        },
        Event::ToolCallEnd {
            session_id: session.to_string(),
            call_id: call_id.to_string(),
            tool: "AskUserQuestion".to_string(),
            error: None,
            duration_ms: 1,
        },
    ] {
        app.handle_event(event).await;
    }
}

#[tokio::test]
async fn test_the_reply_after_the_answer_starts_a_new_message() {
    let mut app = app();
    ask_question(&mut app, SESSION, "q-1", "call-1").await;

    // The call was the last thing the turn said, so the asking message is the
    // transcript's last message and the anchor names it.
    let anchor = app.session.questions.first().and_then(|q| q.anchor.clone());
    let asking = match anchor.clone() {
        Some(id) => app
            .session
            .messages
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .expect("the anchor must name a message in the transcript"),
        None => panic!("the question must be anchored after the asking message"),
    };
    assert_eq!(text_of(&asking), "Before the question.");

    assert!(app.answer_question("q-1", "jest"));
    app.handle_event(Event::TextDelta {
        session_id: SESSION.to_string(),
        text: "Carrying on after the answer.".to_string(),
    })
    .await;

    let after = match anchor {
        Some(id) => app
            .session
            .messages
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .expect("the anchor message must still be in the transcript"),
        None => panic!("the question must be anchored after the asking message"),
    };
    assert_eq!(
        text_of(&after),
        "Before the question.",
        "the anchored message must end at the call, not grow with the reply"
    );
    assert_eq!(
        app.session.messages.last().map(text_of).unwrap_or_default(),
        "Carrying on after the answer.",
        "the reply that follows the answer must be its own message"
    );
}

#[tokio::test]
async fn test_a_parked_sessions_reply_after_the_answer_starts_a_new_message() {
    let mut app = app();
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(PARKED.to_string());
    app.background.insert_front(view);

    ask_question(&mut app, PARKED, "q-1", "call-1").await;

    let parked = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .expect("the parked view must still be open");
    let anchor = parked
        .questions
        .first()
        .and_then(|q| q.anchor.clone())
        .expect("a parked session's question is anchored in its own transcript");
    assert_eq!(
        parked.messages.iter().filter(|m| m.id == anchor).count(),
        1,
        "the anchor must name the parked session's asking message"
    );

    assert!(app.answer_question("q-1", "jest"));
    app.handle_event(Event::TextDelta {
        session_id: PARKED.to_string(),
        text: "Carrying on after the answer.".to_string(),
    })
    .await;

    let parked = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .expect("the parked view must still be open");
    let after = parked
        .messages
        .iter()
        .find(|m| m.id == anchor)
        .expect("the anchor message must still be in the parked transcript");
    assert_eq!(
        text_of(after),
        "Before the question.",
        "a parked session's anchored message must end at the call too"
    );
    assert_eq!(
        parked.messages.last().map(text_of).unwrap_or_default(),
        "Carrying on after the answer.",
        "the parked session's reply must be its own message"
    );
}

#[tokio::test]
async fn test_the_turn_still_ends_with_the_answer_and_the_reply_in_one_message() {
    let mut app = app();
    ask_question(&mut app, SESSION, "q-1", "call-1").await;
    assert!(app.answer_question("q-1", "jest"));
    app.handle_event(Event::TextDelta {
        session_id: SESSION.to_string(),
        text: "Carrying on after the answer.".to_string(),
    })
    .await;

    // The split is one extra message, and the question still names the call it
    // belongs to: the asking message is the one holding the `AskUserQuestion`.
    assert_eq!(
        app.session.messages.len(),
        2,
        "one message for the call, one for the reply"
    );
    let asking = &app.session.messages[0];
    assert_eq!(asking.role, Role::Assistant);
    assert!(
        asking.parts.iter().any(|part| matches!(
            part,
            MessagePart::ToolCall { tool, .. } if tool == "AskUserQuestion"
        )),
        "the first message must carry the call the question belongs to"
    );
    assert_eq!(
        app.session
            .settled_question("q-1")
            .and_then(|r| r.anchor.clone()),
        Some(asking.id.clone()),
        "the settled record must keep the asking message as its anchor"
    );
    assert_eq!(
        asking_calls(&app.session),
        vec!["call-1".to_string()],
        "the call must be recorded once, in the asking message"
    );
}

#[tokio::test]
async fn test_a_finished_turn_still_separates_the_next_one() {
    let mut app = app();
    ask_question(&mut app, SESSION, "q-1", "call-1").await;
    assert!(app.answer_question("q-1", "jest"));
    app.handle_event(Event::TextDelta {
        session_id: SESSION.to_string(),
        text: "Carrying on after the answer.".to_string(),
    })
    .await;
    app.handle_event(Event::MessageEnd {
        session_id: SESSION.to_string(),
        message_id: format!("{SESSION}-turn"),
        reason: FinishReason::Stop,
    })
    .await;
    app.handle_event(Event::TextDelta {
        session_id: SESSION.to_string(),
        text: "A later turn.".to_string(),
    })
    .await;

    // Asking a question must not leave the next delta glued to the reply: the
    // forced break the ask introduced is consumed by the reply itself, and the
    // turn end still starts a message of its own.
    assert_eq!(
        app.session.messages.last().map(text_of).unwrap_or_default(),
        "A later turn."
    );
    assert_eq!(app.session.messages.len(), 3);
}

//! The tool watchdog never fires while the call's question is still waiting
//! for its answer (deep-refactor audit 2026-12-05, AG3-01, and the #177 review).
//!
//! A call that asks the user something (`AskUserQuestion`, or a sudo prompt in
//! Bash, possibly long after the call started) has no deadline of its own: the
//! card settles itself with its default after `ANSWER_TIMEOUT`. A watchdog that
//! ignored the question killed the whole run while the card still promised a
//! default answer.
//!
//! The windows below are scaled down to milliseconds; the processor passes
//! `TOOL_WATCHDOG_TIMEOUT` and `TOOL_QUESTION_WINDOW`.

use std::time::Duration;

use codemason_agent::event::{Event, EventBus};
use codemason_agent::session::processor::{
    TOOL_QUESTION_WINDOW, TOOL_WATCHDOG_TIMEOUT, run_under_tool_watchdog,
};
use codemason_types::question::ANSWER_TIMEOUT;

const BASE: Duration = Duration::from_millis(300);
const WINDOW: Duration = Duration::from_millis(600);

fn question(session_id: &str) -> Event {
    Event::QuestionRequested {
        session_id: session_id.to_string(),
        request_id: "q-1".to_string(),
        question: "Proceed?".to_string(),
        options: Vec::new(),
        default_index: None,
        secret: false,
    }
}

/// A call that asks a question `after` it starts and finishes `finish` after
/// it starts, run under the scaled-down watchdog.
async fn call(asker: &str, after: Duration, finish: Duration) -> Option<&'static str> {
    let bus = std::sync::Arc::new(EventBus::new(16));
    let events = Some(bus.subscribe());
    let tool_bus = std::sync::Arc::clone(&bus);
    let asker = asker.to_string();
    let tool = async move {
        tokio::time::sleep(after).await;
        tool_bus.publish(question(&asker));
        tokio::time::sleep(finish.saturating_sub(after)).await;
        "answered"
    };
    run_under_tool_watchdog(tool, events, "s1", BASE, WINDOW).await
}

#[test]
fn test_answer_deadline_question_window_outlasts_the_answer_deadline() {
    assert!(
        TOOL_QUESTION_WINDOW > ANSWER_TIMEOUT,
        "a question settles at {ANSWER_TIMEOUT:?}, after the watchdog's \
         {TOOL_QUESTION_WINDOW:?} window for it"
    );
}

#[tokio::test]
async fn test_answer_deadline_a_delayed_question_extends_the_watchdog() {
    // The #177 review's case, scaled: the prompt appears late in the call
    // (250 ms of a 300 ms base) and is answered well after the base deadline.
    let out = call("s1", Duration::from_millis(250), Duration::from_millis(700)).await;
    assert_eq!(
        out,
        Some("answered"),
        "the watchdog fired while the question was open"
    );
}

#[tokio::test]
async fn test_answer_deadline_a_call_with_no_question_keeps_the_base_deadline() {
    let started = std::time::Instant::now();
    let out = run_under_tool_watchdog(std::future::pending::<()>(), None, "s1", BASE, WINDOW).await;
    assert_eq!(out, None);
    assert!(started.elapsed() < WINDOW, "fired at the base deadline");
}

#[tokio::test]
async fn test_answer_deadline_another_sessions_question_does_not_extend_it() {
    let out = call("s2", Duration::from_millis(100), Duration::from_millis(700)).await;
    assert_eq!(out, None);
}

#[test]
fn test_answer_deadline_base_is_unchanged() {
    // The base bound for a call that asks nothing stays where it was.
    assert_eq!(TOOL_WATCHDOG_TIMEOUT, Duration::from_secs(5000));
}

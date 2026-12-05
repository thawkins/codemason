//! The tool watchdog outlasts a question's answer deadline (deep-refactor
//! audit 2026-12-05, AG3-01).
//!
//! A call waiting on the user (`AskUserQuestion`, a sudo prompt) has no
//! deadline of its own: the card settles itself with its default after
//! `ANSWER_TIMEOUT`. A watchdog shorter than that killed the whole run while
//! the card still promised a default answer.

use codemason_agent::session::processor::TOOL_WATCHDOG_TIMEOUT;
use codemason_types::question::ANSWER_TIMEOUT;

#[test]
fn test_answer_deadline_settles_before_the_tool_watchdog_fires() {
    assert!(
        TOOL_WATCHDOG_TIMEOUT > ANSWER_TIMEOUT,
        "watchdog {TOOL_WATCHDOG_TIMEOUT:?} fires before an unanswered question \
         settles at {ANSWER_TIMEOUT:?}"
    );
}

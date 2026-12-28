//! `/triggers` backed by stored rules (FR-002): `/triggers add` creates a
//! rule for the current session (refused while the opt-in is off), and
//! `/triggers list` reads what the `trigger_add` tool stored.

//! Env mutation is `unsafe` in edition 2024 and the workspace denies
//! `unsafe_code`, so this target opts back in for the isolation harness; that
//! harness holds a process-global mutex across the async body, so
//! `clippy::await_holding_lock` is allowed too.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use codemason_app_core::status_text;
use codemason_types::trigger::TriggerRule;

mod slash_support;
mod support;

/// Project config with the trigger opt-in on.
const TRIGGERS_ON: &str = r#"{ "defaultAgent": "general", "piegap": { "triggers": true } }"#;

/// The session `app_with_session` opens.
const SESSION: &str = "slash-support";

/// The text of the last chat message.
fn last_text(app: &codemason_app_core::app::App) -> String {
    app.session
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default()
}

#[tokio::test]
async fn test_triggers_add_creates_rule_for_current_session() {
    let (_guard, _env, _temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();

    app.execute_slash_command("/triggers add when x.done exists, run the tests")
        .await;

    assert_eq!(
        app.status,
        status_text::TRIGGERS_ADDED,
        "{}",
        last_text(&app)
    );
    let rows = app.storage.list_trigger_rules_for(SESSION).expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rule.condition, "x.done exists");
    assert_eq!(rows[0].rule.action, "run the tests");
    assert!(rows[0].rule.fire_once);
    assert!(!rows[0].rule.promote_to_chat);
}

#[tokio::test]
async fn test_triggers_add_repeat_and_promote_flags() {
    let (_guard, _env, _temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();

    app.execute_slash_command("/triggers add --repeat --promote when a.log changes, summarise it")
        .await;

    assert_eq!(
        app.status,
        status_text::TRIGGERS_ADDED,
        "{}",
        last_text(&app)
    );
    let row = &app.storage.list_trigger_rules_for(SESSION).expect("list")[0];
    assert_eq!(row.rule.condition, "a.log changes");
    assert!(!row.rule.fire_once);
    assert!(row.rule.promote_to_chat);
}

#[tokio::test]
async fn test_triggers_add_refused_when_gate_off() {
    let (_guard, _env, _temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();

    app.execute_slash_command("/triggers add when x.done exists, run the tests")
        .await;

    assert_eq!(app.status, status_text::TRIGGERS_ADD_REFUSED);
    assert!(last_text(&app).contains("piegap"), "{}", last_text(&app));
    assert_eq!(
        app.storage.count_trigger_rules_for(SESSION).expect("count"),
        0
    );
}

#[tokio::test]
async fn test_triggers_add_rejects_free_text_condition() {
    let (_guard, _env, _temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();

    app.execute_slash_command("/triggers add when the build looks done, run the tests")
        .await;

    assert_eq!(app.status, status_text::TRIGGERS_ADD_REFUSED);
    assert!(
        last_text(&app).contains("<path> exists"),
        "{}",
        last_text(&app)
    );
}

#[tokio::test]
async fn test_triggers_list_reads_storage() {
    let (_guard, _env, _temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    let rule = TriggerRule::new("x.done exists", "run the tests");
    app.storage
        .insert_trigger_rule(SESSION, &rule)
        .expect("insert");

    app.execute_slash_command("/triggers list").await;

    assert_eq!(app.status, status_text::TRIGGERS_LIST);
    assert!(
        last_text(&app).contains(&rule.id.as_str()[..8]),
        "{}",
        last_text(&app)
    );
}

//! `/team test` must run its exercise through a team leader.
//!
//! The prompt is injected into the primary session, and only a team-leader
//! agent may call `team_create` (`not_team_leader` otherwise). A prompt that
//! told the primary to call `team_create` itself failed at step 1 and reported
//! every later step BLOCKED, so the self-test could never pass.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project};

#[tokio::test]
async fn test_team_selftest_prompt_hands_the_exercise_to_a_team_leader() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = app_with_session();
    app.session.selected_model = Some("stub/stub-model".to_string());

    app.execute_slash_command("/team test").await;

    let prompt = app.session.last_prompt.clone();
    assert!(
        prompt.contains("new_agent") && prompt.contains("agent=\"team-leader\""),
        "the primary must start a team-leader agent: {prompt}"
    );
    assert!(
        prompt.contains("wait_agents"),
        "the primary must wait for the leader"
    );
    // The primary's part comes first; the exercise is the leader's task.
    let (primary, leader) = prompt
        .split_once("LEADER TASK:")
        .expect("the exercise is handed over as the leader's task");
    assert!(primary.contains("new_agent"), "handoff in the primary part");
    assert!(
        !primary.contains("`team_create` (blueprint"),
        "the primary is told to create the team itself: {primary}"
    );
    assert!(
        leader.contains("`team_create` (blueprint"),
        "the leader creates the team"
    );
}

/// `/swarm test` must start the swarm itself: no agent tool runs slash
/// commands, so a prompt telling the agent to type `/swarm` could never start
/// one.
#[tokio::test]
async fn test_team_selftest_swarm_test_starts_a_real_swarm() {
    let (_guard, _env, _temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = app_with_session();
    app.session.selected_model = Some("stub/stub-model".to_string());

    app.execute_slash_command("/swarm test").await;

    let state = app
        .session
        .swarm_state
        .as_ref()
        .expect("a swarm is decomposing the self-test goal");
    assert!(
        state.prompt.contains("#[test]"),
        "the swarm runs the self-test goal: {}",
        state.prompt
    );
}

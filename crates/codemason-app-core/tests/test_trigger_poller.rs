//! The dynamic trigger poller (FR-002): one poll tick checks every stored
//! rule's condition, fires a background run on each false-to-true edge
//! (claimed in storage so two pollers never fire one edge), and posts a
//! notice to the owning session.

//! Env mutation is `unsafe` in edition 2024 and the workspace denies
//! `unsafe_code`, so this target opts back in for the isolation harness; that
//! harness holds a process-global mutex across the async body, so
//! `clippy::await_holding_lock` is allowed too.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use std::sync::Arc;

use codemason_app_core::app::trigger_poller::{PollerState, trigger_tick};
use codemason_types::trigger::TriggerRule;

mod slash_support;
mod support;

/// Project config with the trigger opt-in on.
const TRIGGERS_ON: &str = r#"{ "defaultAgent": "general", "piegap": { "triggers": true } }"#;

/// The session `app_with_session` opens.
const SESSION: &str = "slash-support";

/// Store a rule for the test session; returns its id.
fn add_rule(app: &codemason_app_core::app::App, condition: &str, repeat: bool) -> String {
    let mut rule = TriggerRule::new(condition, "run the checks");
    rule.fire_once = !repeat;
    app.storage
        .insert_trigger_rule(SESSION, &rule)
        .expect("insert rule");
    rule.id.as_str().to_string()
}

/// One tick of `state` against the app's storage and processor.
async fn tick(app: &codemason_app_core::app::App, state: &mut PollerState) -> usize {
    trigger_tick(&app.storage, &app.session_processor, state).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_fires_once_when_file_appears() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    add_rule(&app, "x.done exists", false);
    let mut state = PollerState::default();

    assert_eq!(tick(&app, &mut state).await, 0, "the file is not there yet");
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    assert_eq!(tick(&app, &mut state).await, 1, "the file appeared");
    assert_eq!(
        tick(&app, &mut state).await,
        0,
        "a fire-once rule fires once"
    );
    let row = &app.storage.list_trigger_rules_for(SESSION).expect("list")[0];
    assert!(!row.rule.enabled, "a fired fire-once rule is disabled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_repeating_rule_fires_per_edge() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    add_rule(&app, "x.done exists", true);
    let flag = temp.path().join("x.done");
    let mut state = PollerState::default();
    let mut fired = 0;

    for present in [true, false, true, false, true] {
        if present {
            std::fs::write(&flag, "").expect("create flag");
        } else {
            std::fs::remove_file(&flag).expect("remove flag");
        }
        fired += tick(&app, &mut state).await;
        fired += tick(&app, &mut state).await;
    }
    assert_eq!(fired, 3, "one fire per false-to-true edge, never capped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_fires_on_first_check_when_already_true() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    add_rule(&app, "x.done exists", false);

    assert_eq!(tick(&app, &mut PollerState::default()).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_drops_rules_of_deleted_sessions() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    let mut rule = TriggerRule::new("x.done exists", "run the checks");
    rule.fire_once = false;
    app.storage
        .insert_trigger_rule("no-such-session", &rule)
        .expect("insert orphan rule");

    assert_eq!(tick(&app, &mut PollerState::default()).await, 0);
    assert!(
        app.storage
            .list_trigger_rules_for("no-such-session")
            .expect("list")
            .is_empty(),
        "a rule whose session is gone is deleted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_second_state_cannot_double_fire() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    add_rule(&app, "x.done exists", true);
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");

    // Two pollers sharing one database, like the TUI and the GUI.
    let first = tick(&app, &mut PollerState::default()).await;
    let second = tick(&app, &mut PollerState::default()).await;
    assert_eq!(first + second, 1, "one edge fires exactly once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_skips_rules_when_gate_off() {
    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    add_rule(&app, "x.done exists", false);

    assert_eq!(tick(&app, &mut PollerState::default()).await, 0);
}

/// The condition of a rule that an agent of a scheduled job made is a command of
/// that job, so the rules of the process do not decide about it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_checks_a_rule_of_a_job_by_the_rules_of_its_folder() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    let allow = serde_json::json!([
        { "permission": "bash:execute", "pattern": "**", "action": "allow" }
    ]);
    let allow = serde_json::from_value(allow).expect("rules");
    *app.session_processor.permission_checker.write() =
        codemason_agent::permission::PermissionChecker::new(allow);
    let ran = temp.path().join("ran");
    add_rule(&app, "command test -d . && touch ran succeeds", true);
    tick(&app, &mut PollerState::default()).await;
    assert!(ran.exists(), "the rules of the process allow it");
    std::fs::remove_file(&ran).expect("remove");

    let folder = temp.path().join("job");
    std::fs::create_dir_all(folder.join(".codemason")).expect("job folder");
    let run = codemason_storage::ScheduledRun {
        workflow: Some("flow".into()),
        ..codemason_storage::ScheduledRun::start(
            "job-run".into(),
            codemason_storage::JobSource::App,
            "job".into(),
            folder.display().to_string(),
            codemason_storage::RunTrigger::Manual,
            "local".into(),
        )
    };
    let owner = codemason_storage::RunOwner {
        token: "engine",
        now_ms: 0,
        stale_before_ms: -1,
    };
    assert!(app.storage.start_scheduled_run(&run, owner).expect("run"));
    let workflow_run = codemason_storage::NewWorkflowRun {
        id: "wf".into(),
        name: "flow".into(),
        source: "{}".into(),
        inputs_json: "{}".into(),
        blueprints_json: None,
        working_dir: folder.display().to_string(),
        run_session_id: SESSION.into(),
        starter_session_id: None,
    };
    let linked =
        app.storage
            .insert_job_workflow_run(&workflow_run, "runner", "job-run", "engine", 0);
    assert!(linked.expect("link"));
    // Without a rule for it, and with a config that cannot be read.
    for config in [TRIGGERS_ON, "{ not json"] {
        std::fs::write(folder.join(".codemason/codemason.json"), config).expect("config");
        assert_eq!(tick(&app, &mut PollerState::default()).await, 0);
        assert!(!ran.exists(), "{config}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_publishes_notice() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    let id = add_rule(&app, "x.done exists", false);
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    let mut events = Arc::clone(&app.session_processor.event_bus).subscribe();

    assert_eq!(tick(&app, &mut PollerState::default()).await, 1);
    let mut notices = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let codemason_types::event::Event::AgentNotice {
            session_id,
            message,
        } = event
        {
            notices.push((session_id, message));
        }
    }
    assert!(
        notices
            .iter()
            .any(|(session, message)| session == SESSION && message.contains(&id)),
        "the owning session is told the trigger fired: {notices:?}"
    );
}

/// A `changes` rule fires once per modification even with two pollers
/// (TUI and GUI) on one database whose ticks interleave: the baseline lives
/// in storage, not in each process's memory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_changes_rule_fires_once_across_two_pollers() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    support::attach_leader_runtime(&mut app);
    let log = temp.path().join("a.log");
    std::fs::write(&log, "one").expect("write log");
    add_rule(&app, "a.log changes", true);
    let (mut tui, mut gui) = (PollerState::default(), PollerState::default());

    // Both take their baseline.
    assert_eq!(tick(&app, &mut tui).await + tick(&app, &mut gui).await, 0);
    std::fs::write(&log, "one two").expect("change log");
    // The TUI sees the change and fires, then sees it settle...
    let mut fired = tick(&app, &mut tui).await;
    fired += tick(&app, &mut tui).await;
    // ...before the GUI's next tick: it must not fire the same change again.
    fired += tick(&app, &mut gui).await;
    assert_eq!(fired, 1, "one modification, one fire");
}

/// A promoted run's reply reaches the owning session even when that
/// session's turn drains (and reaps) finished detached tasks before the
/// watcher reads the result.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_trigger_tick_promoted_result_survives_a_drain() {
    let (_guard, _env, temp) = slash_support::enter_project(TRIGGERS_ON);
    let mut app = slash_support::app_with_session();
    // The run hits the unregistered test model and is cut off after 1 s.
    let manager = support::attach_runtime(&mut app, 1);
    let mut rule = TriggerRule::new("x.done exists", "run the checks");
    rule.promote_to_chat = true;
    app.storage
        .insert_trigger_rule(SESSION, &rule)
        .expect("insert rule");
    std::fs::write(temp.path().join("x.done"), "").expect("create flag");
    let mut events = Arc::clone(&app.session_processor.event_bus).subscribe();

    assert_eq!(tick(&app, &mut PollerState::default()).await, 1);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut promoted = false;
    while !promoted && tokio::time::Instant::now() < deadline {
        // The owning session's turn reaps finished detached tasks.
        let _ = manager.drain_completed(SESSION).await;
        while let Ok(event) = events.try_recv() {
            if let codemason_types::event::Event::AgentNotice { message, .. } = event {
                promoted |= message.contains("result:");
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(promoted, "the promoted reply was lost to the drain");
}

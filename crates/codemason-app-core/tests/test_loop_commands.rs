//! `/loop pause`, `/loop resume`, `/loop stop` and `/loop status`, and what the
//! session shows of a paused loop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::llm::ChatRequest;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::storage::{LoopRunState, RunOwner, SavedLoop};
use codemason_app_core::app::{App, RollbackOfferState, slash_runs_mid_turn};
use codemason_app_core::session_map::Work;
use codemason_app_core::status_text;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers, handle_key};
use crate::test_loop_dialog::make_scripted_app;
use crate::test_session_map::{ALL, fresh};
use crate::test_session_map_events::{loop_event, tick};

const OTHER: &str = "another-process";

/// The session in view.
fn view_id(app: &App) -> String {
    app.session.session_id.clone().expect("a session")
}

/// Stores a loop of `id` that another process runs, 41 steps in.
fn store_running(app: &App, id: &str, goal: &str) {
    let mut spec = LoopSpec::new("general", goal);
    spec.max_steps = Some(512);
    spec.checkpoints = false;
    let now = chrono::Utc::now();
    let run = SavedLoop {
        session_id: id.to_string(),
        spec: serde_json::to_string(&spec).expect("JSON"),
        state: LoopRunState::Running,
        steps: 41,
        tokens: 182_000,
        goal_checks: 0,
        pause_reason: None,
        last_check: Some("3 tests still fail".to_string()),
        started_at: now.timestamp(),
        changed_at: now.timestamp(),
    };
    let owner = RunOwner {
        token: OTHER,
        now_ms: now.timestamp_millis(),
        stale_before_ms: 0,
    };
    assert!(app.storage.begin_loop(&run, owner).expect("stored"));
}

/// The same, paused because the app was closed.
fn store_paused(app: &App, id: &str, goal: &str) {
    store_running(app, id, goal);
    let paused = app.storage.pause_loop(id, OTHER, "codemason was closed");
    assert!(paused.expect("paused"));
}

fn state_of(app: &App, id: &str) -> Option<LoopRunState> {
    let loops = app.storage.saved_loops().expect("loops");
    let run = loops.into_iter().find(|run| run.session_id == id);
    run.map(|run| run.state)
}

/// The transcript of the session in view.
fn transcript(app: &App) -> String {
    let texts: Vec<String> = app
        .session
        .messages
        .iter()
        .map(codemason_agent::message::Message::text_content)
        .collect();
    texts.join("\n---\n")
}

/// Hands the app its events until the one of `kind`.
async fn events_until(app: &mut App, rx: &mut tokio::sync::broadcast::Receiver<Event>, kind: &str) {
    let all = async {
        loop {
            let event = rx.recv().await.expect("an event");
            let is_last = event.type_name() == kind;
            app.handle_event(event).await;
            if is_last {
                break;
            }
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), all).await;
    ended.unwrap_or_else(|_| panic!("no {kind}: {}", transcript(app)));
}

/// What the model was asked, all messages of all requests.
fn asked(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> Vec<String> {
    let requests = captured.lock().expect("requests");
    requests
        .iter()
        .map(|request| format!("{:?}", request.messages))
        .collect()
}

#[tokio::test]
async fn test_loop_words_alone_are_commands() {
    for (word, says) in [
        ("pause", status_text::LOOP_NONE_RUNS),
        ("resume", status_text::LOOP_NOTHING_TO_RESUME),
        ("stop", status_text::LOOP_NONE_RUNS),
        ("status", status_text::LOOP_STATUS),
    ] {
        let (mut app, _) = make_scripted_app();
        app.execute_slash_command(&format!("/loop {word}")).await;
        assert_eq!(app.status, says, "{word}");
        assert!(app.session.cancel_flag.is_none(), "{word} starts nothing");

        app.execute_slash_command(&format!("/loop {word} fix the header"))
            .await;
        let shown = format!("[loop {word}] fix the header");
        assert!(transcript(&app).contains(&shown), "{}", transcript(&app));
    }
}

#[test]
fn test_loop_pause_and_stop_run_mid_turn() {
    for line in [
        "/loop pause",
        "/loop stop",
        "/loop status",
        "/loop  STOP ",
        "loop pause",
    ] {
        assert!(slash_runs_mid_turn(line), "{line}");
    }
    for line in [
        "/loop",
        "/loop resume",
        "/loop stop the clock",
        "/loop pause it",
        "/loop status page",
        "/loop coder stop",
        "/loops stop",
    ] {
        assert!(!slash_runs_mid_turn(line), "{line}");
    }
}

#[tokio::test]
async fn test_pause_and_stop_ask_the_running_loop() {
    for (word, says) in [
        ("pause", status_text::LOOP_PAUSING),
        ("stop", status_text::LOOP_STOPPING),
    ] {
        let (mut app, _) = make_scripted_app();
        let id = view_id(&app);
        app.execute_slash_command("/loop general a goal").await;
        while !app.session_processor.loop_active(&id).await {
            tokio::task::yield_now().await;
        }
        app.execute_slash_command(&format!("/loop {word}")).await;
        assert_eq!(app.status, says);
        let flag = app.session.cancel_flag.as_ref().expect("a turn");
        let is_halted = flag.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(is_halted, word == "stop", "a pause lets the step end");
    }
}

#[tokio::test]
async fn test_stop_ends_a_paused_loop() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "a goal");
    let mut rx = app.event_bus.subscribe();
    app.execute_slash_command("/loop stop").await;
    events_until(&mut app, &mut rx, "LoopTerminated").await;
    assert_eq!(state_of(&app, &id), None);
    let text = transcript(&app);
    assert!(text.contains("interrupted - 41 iterations"), "{text}");
}

/// Its end offers to roll files back, and the turn may be writing them.
#[tokio::test]
async fn test_stop_of_a_paused_loop_waits_for_the_turn() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "a goal");
    app.session.is_processing = true;
    app.execute_slash_command("/loop stop").await;
    assert_eq!(app.status, "loop: a turn runs - stop it afterwards");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(state_of(&app, &id), Some(LoopRunState::Paused));
}

/// Another process runs it, so neither word can reach it.
#[tokio::test]
async fn test_a_loop_of_another_process_is_left_alone() {
    for word in ["pause", "stop", "resume"] {
        let (mut app, _) = make_scripted_app();
        let id = view_id(&app);
        store_running(&app, &id, "a goal");
        app.execute_slash_command(&format!("/loop {word}")).await;
        assert_eq!(app.status, status_text::LOOP_RUNS_ELSEWHERE, "{word}");
        assert_eq!(state_of(&app, &id), Some(LoopRunState::Running));
        assert!(app.session.cancel_flag.is_none());
    }
}

#[tokio::test]
async fn test_new_loop_is_refused_while_one_is_paused() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "the old goal");

    app.execute_slash_command("/loop general the new goal")
        .await;
    let text = transcript(&app);
    assert!(text.contains("/loop resume"), "{text}");
    assert!(text.contains("/loop stop"), "{text}");
    assert!(!text.contains("[loop general]"), "{text}");
    assert!(app.session.cancel_flag.is_none());

    app.execute_slash_command("/loop").await;
    let setup = app.loop_setup.as_mut().expect("the dialog");
    setup.goal_field.insert_str("the new goal");
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    handle_key(&mut app, enter).await;
    let setup = app.loop_setup.as_ref().expect("the dialog stays");
    assert_eq!(setup.goal_field.text(), "the new goal");
    let error = setup.error.as_deref().unwrap_or_default();
    assert!(error.contains("/loop resume"), "{error}");
    assert!(error.contains("/loop stop"), "{error}");
    assert_eq!(state_of(&app, &id), Some(LoopRunState::Paused));
}

#[tokio::test]
async fn test_resume_needs_provider_model_and_no_turn() {
    type Break = fn(&mut App);
    let cases: [(Break, &str); 3] = [
        (
            |app| app.configured_provider = None,
            status_text::LOOP_NEEDS_PROVIDER,
        ),
        (
            |app| app.session.selected_model = None,
            status_text::LOOP_NEEDS_MODEL,
        ),
        (
            |app| app.session.is_processing = true,
            status_text::LOOP_NEEDS_END_OF_TURN,
        ),
    ];
    for (break_it, says) in cases {
        let (mut app, _) = make_scripted_app();
        let id = view_id(&app);
        store_paused(&app, &id, "a goal");
        break_it(&mut app);
        app.resume_loop(&id);
        assert_eq!(app.status, says);
        assert_eq!(state_of(&app, &id), Some(LoopRunState::Paused));
        assert!(!transcript(&app).contains("[loop resumed]"));
    }
}

#[tokio::test]
async fn test_resume_sends_one_message() {
    let (mut app, captured) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "fix the header");
    app.session.input = "a half written message".to_string();
    let mut rx = app.event_bus.subscribe();
    app.resume_loop(&id);
    app.resume_loop(&id);
    events_until(&mut app, &mut rx, "MessageEnd").await;

    let text = transcript(&app);
    assert_eq!(text.matches("[loop resumed] fix the header").count(), 1);
    assert!(text.contains("completed - 42 iterations"), "{text}");
    assert_eq!(app.session.input, "a half written message");
    let asked = asked(&captured);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("fix the header"), "{asked:?}");
    assert!(asked[0].contains("3 tests still fail"), "{asked:?}");
}

/// Someone else takes the loop after this app has looked.
#[tokio::test]
async fn test_resume_that_comes_too_late_frees_the_session() {
    let (mut app, captured) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "a goal");
    let mut rx = app.event_bus.subscribe();
    app.resume_loop(&id);
    // The task of the resume has not run yet: this runtime has one thread.
    let owner = RunOwner {
        token: OTHER,
        now_ms: chrono::Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let taken = app.storage.claim_paused_loop(&id, owner).expect("claimed");
    assert!(taken.is_some());
    events_until(&mut app, &mut rx, "AgentError").await;
    assert!(app.status.contains("running already"), "{}", app.status);
    assert!(!app.session.is_processing);
    assert!(app.session.cancel_flag.is_none(), "the next message can go");
    assert_eq!(asked(&captured), [""; 0]);
}

/// Nothing went on, so nothing in the session says that it did.
#[tokio::test]
async fn test_resume_that_is_refused_leaves_no_trace() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "a goal");
    app.session.pending_rollback = Some(RollbackOfferState {
        session_id: id.clone(),
        status: "completed".to_string(),
        iterations: 3,
        diffstat: "+1 -0".to_string(),
        files: vec!["a.txt".to_string()],
        ..RollbackOfferState::default()
    });
    let mut rx = app.event_bus.subscribe();
    app.resume_loop(&id);
    assert!(
        app.session.pending_rollback.is_none(),
        "not while it starts"
    );
    let owner = RunOwner {
        token: OTHER,
        now_ms: chrono::Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let taken = app.storage.claim_paused_loop(&id, owner).expect("claimed");
    assert!(taken.is_some());
    events_until(&mut app, &mut rx, "AgentError").await;
    let offer = app.session.pending_rollback.as_ref();
    assert_eq!(offer.expect("the offer is back").iterations, 3);
    let text = transcript(&app);
    assert!(!text.contains("[loop resumed]"), "{text}");
    let map = fresh(&mut app, ALL);
    let shown = map.projects.iter().flat_map(|project| &project.sessions);
    let failed = shown.filter(|session| session.work == Work::Failed).count();
    assert_eq!(failed, 0, "no turn has run");
}

/// Another process stores a loop between the look and the start of this one.
#[tokio::test]
async fn test_new_loop_that_is_refused_leaves_no_trace() {
    let (mut app, captured) = make_scripted_app();
    let id = view_id(&app);
    let offer = RollbackOfferState {
        session_id: id.clone(),
        iterations: 3,
        ..RollbackOfferState::default()
    };
    app.session.pending_rollback = Some(offer);
    let mut rx = app.event_bus.subscribe();
    app.execute_slash_command("/loop general the new goal")
        .await;
    assert!(transcript(&app).contains("[loop general] the new goal"));
    store_running(&app, &id, "the goal of the other");
    events_until(&mut app, &mut rx, "AgentError").await;

    let text = transcript(&app);
    assert!(!text.contains("the new goal"), "{text}");
    assert!(app.status.contains("another loop"), "{}", app.status);
    assert!(!app.session.is_processing);
    assert!(app.session.cancel_flag.is_none(), "the next message can go");
    let offer = app.session.pending_rollback.as_ref();
    assert_eq!(offer.expect("still open").iterations, 3);
    assert_eq!(asked(&captured), [""; 0]);
    let row = app.storage.saved_loops().expect("loops").remove(0);
    assert!(row.spec.contains("the goal of the other"), "{}", row.spec);
}

/// Another error at that moment says nothing of the loop.
#[tokio::test]
async fn test_resume_is_not_undone_by_another_error() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    store_paused(&app, &id, "a goal");
    app.resume_loop(&id);
    app.handle_event(Event::AgentError {
        session_id: id,
        error: "update: no network".to_string(),
    })
    .await;
    let text = transcript(&app);
    assert!(text.contains("[loop resumed]"), "{text}");
}

/// The count of steps that the loop goes on from, which is in its first event.
async fn resumed_at(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> u64 {
    let wait = async {
        loop {
            if let Event::LoopResumed { iterations, .. } = rx.recv().await.expect("an event") {
                return iterations;
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(10), wait).await;
    found.expect("it is resumed")
}

#[tokio::test]
async fn test_resume_takes_the_ended_loop() {
    for (status, steps, goes_on_at) in [
        ("interrupted", 7, Some(7)),
        ("error", 7, Some(7)),
        ("budget_exhausted", 7, Some(0)),
        ("completed", 7, None),
    ] {
        let (mut app, _) = make_scripted_app();
        let id = view_id(&app);
        let spec = LoopSpec::new("general", "fix the header");
        app.session_processor.start_loop(&id, spec).await;
        tick(&mut app).await;
        let condition = codemason_agent::session::loop_state::StopCondition::HumanIntervention;
        let end = app
            .session_processor
            .terminate_loop(&id, condition, None, None);
        end.await.expect("it ran");
        loop_event(&mut app, &id, status, steps, None).await;
        app.session.pending_rollback = Some(RollbackOfferState {
            session_id: id.clone(),
            status: status.to_string(),
            iterations: steps,
            diffstat: String::new(),
            files: Vec::new(),
            ..RollbackOfferState::default()
        });

        let mut rx = app.event_bus.subscribe();
        app.execute_slash_command("/loop resume").await;
        let Some(goes_on_at) = goes_on_at else {
            assert_eq!(app.status, status_text::LOOP_NOTHING_TO_RESUME);
            assert!(app.session.pending_rollback.is_some(), "nothing changed");
            continue;
        };
        assert_eq!(resumed_at(&mut rx).await, goes_on_at, "{status}");
        assert!(app.session.pending_rollback.is_none(), "{status}");
        assert!(transcript(&app).contains("[loop resumed] fix the header"));
    }
}

#[tokio::test]
async fn test_loop_status() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    app.execute_slash_command("/loop status").await;
    assert!(transcript(&app).contains("no loop"), "{}", transcript(&app));

    app.session.messages.clear();
    store_running(&app, &id, "fix the header");
    app.execute_slash_command("/loop status").await;
    let text = transcript(&app);
    for part in [
        "fix the header",
        "running",
        "41 of 512",
        "182000",
        "3 tests still fail",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }

    app.session.messages.clear();
    let paused = app.storage.pause_loop(&id, OTHER, "paused by you");
    assert!(paused.expect("paused"));
    app.execute_slash_command("/loop status").await;
    let text = transcript(&app);
    for part in ["paused - paused by you", "/loop resume", "/loop stop"] {
        assert!(text.contains(part), "{part}: {text}");
    }

    let mut rx = app.event_bus.subscribe();
    app.execute_slash_command("/loop stop").await;
    events_until(&mut app, &mut rx, "LoopTerminated").await;
    app.session.messages.clear();
    app.execute_slash_command("/loop status").await;
    let text = transcript(&app);
    assert!(
        text.contains("ended - Loop stopped: stopped while"),
        "{text}"
    );
    assert!(text.contains("fix the header"), "{text}");
    assert!(text.contains("41 of 512"), "{text}");
    assert!(text.contains("/loop resume"), "{text}");
}

/// It runs elsewhere, so `/loop resume` would be refused here.
#[tokio::test]
async fn test_loop_that_was_taken_over_offers_no_resume() {
    let (mut app, _) = make_scripted_app();
    let session_id = view_id(&app);
    app.handle_event(Event::LoopPaused {
        session_id,
        reason: codemason_agent::session::loop_store::TAKEN_OVER.to_string(),
        iterations: 3,
    })
    .await;
    let text = transcript(&app);
    assert!(text.contains("another codemason process"), "{text}");
    assert!(!text.contains("/loop resume"), "{text}");
}

#[tokio::test]
async fn test_loop_paused_event_is_shown() {
    let (mut app, _) = make_scripted_app();
    let id = view_id(&app);
    crate::test_session_map::edit(&mut app, "behind", |_| {});
    for session_id in [id, "behind".to_string()] {
        app.handle_event(Event::LoopPaused {
            session_id,
            reason: "10 checks not met".to_string(),
            iterations: 3,
        })
        .await;
    }
    let in_view = transcript(&app);
    let behind = app.background.iter().find(|v| v.messages.len() == 1);
    let behind = behind.expect("it is told too").messages[0].text_content();
    for text in [in_view, behind] {
        for part in ["paused - 3 iterations", "10 checks not met", "/loop resume"] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }
}

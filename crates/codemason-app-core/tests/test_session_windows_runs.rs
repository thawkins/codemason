//! Sessions in windows of their own, or parked, with what the session map
//! brought: a paused `/spec impl` run whose wake-ups of Auto-fix wait, a turn
//! whose error came before its end, and the state on the map.
//!
//! The waits of a queue ask about the entry that goes out next. Behind a paused
//! run that is not the front one when that is a wake-up.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, ConfiguredProvider, HOUSEKEEPING_INTERVAL, MessageOrigin, ProviderSource, QueuedInput,
};
use codemason_app_core::session_map::Work;
use codemason_storage::SessionKind;

use crate::test_session_map::{ALL, app_with, fresh, question, session, turn_ends, turn_starts};
use crate::test_spec_impl_failed_turn::{Fault, Run};

fn queued(text: &str, origin: MessageOrigin) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin,
    }
}

/// The texts in the queue of `s`.
fn queue(run: &Run) -> Vec<&str> {
    let queue = run.view().input_queue.iter();
    queue.map(|entry| entry.text.as_str()).collect()
}

/// Session `s`, selected, whose run was stopped, with a wake-up and then `texts`
/// in its queue.
async fn paused(texts: &[&str]) -> Run {
    let mut run = Box::pin(Run::new(Fault::None, false)).await;
    run.app.session.is_processing = false;
    run.app.session.agent_halted = true;
    let queue = &mut run.app.session.input_queue;
    queue.push_back(queued("wake up", MessageOrigin::Autofix));
    for text in texts {
        queue.push_back(queued(text, MessageOrigin::User));
    }
    run
}

/// One housekeeping pass, also right after another one.
async fn pass(app: &mut App) {
    app.jobs_last_poll = Instant::now()
        .checked_sub(HOUSEKEEPING_INTERVAL)
        .expect("uptime");
    let processor = std::sync::Arc::clone(&app.session_processor);
    app.housekeeping(&processor).await;
}

/// Lets the queue of `s` go on, wherever `s` is.
async fn advance(run: &mut Run) {
    codemason_app_core::app::with_open_session_for_tests(&mut run.app, "s", |app| {
        app.session.queue_awaits_drain = true;
    });
    run.app.resume_queue_after_compaction().await;
    run.app.poll_background_sessions().await;
}

/// A command acts on what is on the screen, so it waits while nothing shows its
/// session, also behind a wake-up that waits itself.
#[tokio::test]
async fn a_command_behind_a_waiting_wake_up_waits_for_its_session() {
    let mut run = paused(&["/status"]).await;
    run.app.switch_to_session("other").expect("leave it");
    advance(&mut run).await;
    assert_eq!(queue(&run), ["wake up", "/status"], "nothing shows it");

    run.app.switch_to_session("s").expect("select it");
    pass(&mut run.app).await;
    assert_eq!(queue(&run), ["wake up"], "the command ran");
}

/// The same for a command that waits until the dialog in another window is
/// closed.
#[tokio::test]
async fn a_command_behind_a_waiting_wake_up_waits_for_a_dialog() {
    let mut run = paused(&["/status"]).await;
    run.app.switch_to_session("other").expect("leave it");
    run.app.open_session_window("s").expect("window");
    run.app.note_frontend_dialog(true, None);
    advance(&mut run).await;
    assert_eq!(queue(&run), ["wake up", "/status"], "a dialog is open");

    run.app.note_frontend_dialog(false, None);
    assert!(run.app.has_pending_work(), "nothing else wakes the app");
    pass(&mut run.app).await;
    assert_eq!(queue(&run), ["wake up"], "the command ran");
}

/// The queue of a window stops behind a command that the main window runs. What
/// is left goes on past the wake-up once that is done.
#[tokio::test]
async fn a_queue_goes_on_past_a_wake_up_after_the_main_window() {
    let mut run = paused(&["/log", "go on"]).await;
    run.app.switch_to_session("other").expect("leave it");
    run.app.open_session_window("s").expect("window");
    advance(&mut run).await;
    assert_eq!(queue(&run), ["wake up", "go on"], "`/log` comes first");

    for request in run.app.take_main_requests() {
        run.app.run_main_request(request).await;
    }
    assert!(run.app.has_pending_work(), "nothing else wakes the app");
    pass(&mut run.app).await;
    assert_eq!(queue(&run), ["wake up"]);
    assert!(run.view().cancel_flag.is_some(), "the prompt was sent");
}

/// Nothing in the queue may go out until the user takes the run up again, so the
/// app sleeps, though the queue was left for something that is over.
#[tokio::test]
async fn a_queue_of_waiting_wake_ups_does_not_keep_the_app_awake() {
    for has_window in [false, true] {
        let mut run = paused(&[]).await;
        if has_window {
            run.app.switch_to_session("other").expect("leave it");
            run.app.open_session_window("s").expect("window");
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            pass(&mut run.app).await;
            run.app.history_dirty = false;
            if !run.app.has_pending_work() {
                break;
            }
            assert!(Instant::now() < deadline, "window: {has_window}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mark = |app: &mut App| app.session.queue_awaits_focus = true;
        codemason_app_core::app::with_open_session_for_tests(&mut run.app, "s", mark);
        assert!(!run.app.has_pending_work(), "window: {has_window}");
        assert_eq!(queue(&run), ["wake up"], "window: {has_window}");
    }
}

/// Session `s` without a run, whose queue was left for something that is over, and
/// whose turn `first` has ended with `fault` before the app has heard of it. `later`
/// and `last` are in the queue.
async fn ended_unheard(fault: Fault) -> Run {
    let mut run = Box::pin(Run::new(fault, false)).await;
    run.app.session.is_processing = false;
    run.app.session.spec_impl_state = None;
    run.app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Scripted".to_string(),
        source: ProviderSource::Database,
    });
    for text in ["first", "later", "last"] {
        let entry = queued(text, MessageOrigin::User);
        run.app.session.input_queue.push_back(entry);
    }
    run.app.advance_input_queue().await;
    assert_eq!(queue(&run), ["later", "last"], "the first one was sent");
    run.app.session.queue_awaits_focus = true;
    let deadline = Instant::now() + Duration::from_secs(20);
    let is_over = |run: &Run| {
        let flag = run.view().cancel_flag.as_ref();
        flag.is_none_or(|flag| std::sync::Arc::strong_count(flag) == 1)
    };
    while !is_over(&run) {
        assert!(Instant::now() < deadline, "the turn ends");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    run
}

/// A turn can be over before the app has handled what it published. The queue
/// waits for that: the late error or end would end the next turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_queue_waits_for_the_events_of_a_turn_that_is_over() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Steps, Fault::Length, Fault::None] {
        let mut run = Box::pin(ended_unheard(fault)).await;
        run.app.resume_queue_after_focus().await;
        let unheard = ["later", "last"];
        assert_eq!(queue(&run), unheard, "{fault:?}: not handled yet");

        run.configure(Fault::AcpHangs);
        let wait = Duration::from_millis(700);
        while let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
            run.app.handle_event(event.expect("an event")).await;
            run.app.resume_queue_after_focus().await;
        }
        if queue(&run) != ["last"] || run.view().cancel_flag.is_none() {
            let has_flag = run.view().cancel_flag.is_some();
            wrong.push(format!(
                "{fault:?}: queued {:?}, Stop: {has_flag}",
                queue(&run)
            ));
        }
    }
    assert!(wrong.is_empty(), "one turn at a time: {wrong:#?}");
}

/// Stop was pressed while that turn ran. Its late error is no failure then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_is_over_unheard_stays_stopped() {
    let mut run = Box::pin(ended_unheard(Fault::Client)).await;
    let flag = run.view().cancel_flag.as_ref().expect("a turn");
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
    run.app.resume_queue_after_focus().await;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), run.bus.recv());
        let event = event.await.expect("its error").expect("an event");
        let is_error = matches!(event, Event::AgentError { .. });
        run.app.handle_event(event).await;
        if is_error {
            break;
        }
    }
    assert!(run.view().agent_halted, "the user stopped it");
}

/// The queue waits one pass for a turn that is over, and one for the next such
/// turn: the wait for the first is not taken for that of the second.
#[tokio::test]
async fn a_stopped_queue_waits_one_pass_for_each_turn() {
    let mut run = paused(&["later"]).await;
    run.app.session.spec_impl_state = None;
    run.app.session.input_queue.pop_front();
    run.app.session.queue_awaits_focus = true;
    for turn in ["first", "second"] {
        // Nobody else holds it, so the turn is over.
        run.app.session.cancel_flag = Some(std::sync::Arc::default());
        run.app.resume_queue_after_focus().await;
        assert_eq!(queue(&run), ["later"], "{turn}");
    }
    run.app.resume_queue_after_focus().await;
    assert!(queue(&run).is_empty(), "nothing came of it");
}

/// The user was told of the error of a turn when it came. That the turn has ended
/// is no news then, also for a session with a window that nobody looks at.
#[tokio::test]
async fn a_failed_turn_in_a_window_notifies_once() {
    let mut run = Box::pin(Run::new(Fault::None, false)).await;
    let log = run.app.cwd_path.join("hook.log");
    let mut config = codemason_config::Config::default();
    config.hooks = vec![serde_json::json!({
        "trigger": "on_notification",
        "command": format!("echo $CODEMASON_NOTIFICATION_KIND >> '{}'", log.display()),
    })];
    *run.app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: std::sync::Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    run.app.session.spec_impl_state = None;
    run.app.session.cancel_flag = Some(std::sync::Arc::clone(&flag));
    run.app.switch_to_session("other").expect("leave it");
    run.app.open_session_window("s").expect("window");

    turn_starts(&mut run.app, "s").await;
    let error = Event::AgentError {
        session_id: "s".to_string(),
        error: "it failed".to_string(),
    };
    run.app.handle_event(error).await;
    let reason = codemason_agent::event::FinishReason::Stop;
    turn_ends(&mut run.app, "s", reason).await;
    drop(flag);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let told = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(told, "failed\n");
}

/// A session with a window is on the map as any other, selected or not, and also
/// while its window is drawn.
#[tokio::test]
async fn sessions_with_windows_are_on_the_map() {
    let (_temp, mut app) = app_with(&["a", "b"]);
    for id in ["a", "b"] {
        app.switch_to_session(id).expect("open it");
        app.open_session_window(id).expect("window");
    }
    turn_starts(&mut app, "a").await;
    turn_starts(&mut app, "b").await;
    let ask = |app: &mut App| app.session.questions.push(question("a"));
    codemason_app_core::app::with_open_session_for_tests(&mut app, "a", ask);

    let check = |app: &mut App, case: &str| {
        let map = fresh(app, ALL);
        assert_eq!(session(&map, "a").work, Work::NeedsAnswer, "{case}");
        assert_eq!(session(&map, "b").work, Work::Working, "{case}");
        let shown = map.projects.iter().flat_map(|it| &it.sessions).count();
        assert_eq!(shown, 2, "{case}: each once");
    };
    check(&mut app, "between two frames");
    for id in ["a", "b"] {
        let entered = app.enter_session(id).expect("enter");
        check(&mut app, id);
        app.leave_session(entered);
    }
    turn_ends(&mut app, "b", codemason_agent::event::FinishReason::Stop).await;
    let map = fresh(&mut app, ALL);
    let work = session(&map, "b").work;
    assert_eq!(work, Work::Unread, "nobody looks at its window");
}

/// The map has the sessions of the session list. The one session of a job that
/// was created in the app is among them, a run of a job from the config is not.
#[test]
fn the_map_lists_job_sessions_as_the_session_list_does() {
    let (_temp, mut app) = app_with(&["own"]);
    for (id, kind) in [
        ("app-job", SessionKind::Scheduled),
        ("config-run", SessionKind::ScheduledRun),
    ] {
        let created = app.storage.create_session_with(id, "/work/app", None, kind);
        created.expect("session");
    }
    let map = fresh(&mut app, ALL);
    let sessions = map.projects.iter().flat_map(|it| &it.sessions);
    let mut ids: Vec<&str> = sessions.map(|it| it.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["app-job", "own"]);
}

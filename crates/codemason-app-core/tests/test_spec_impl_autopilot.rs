//! Autopilot leaves a paused `/spec impl` run alone: only a prompt of the user
//! continues it, and then autopilot works as before.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`. As
//! in the running app, the polls that send autopilot's prompt come between the
//! events.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::{self, MessageOrigin, QueuedInput};
use codemason_app_core::status_text;
use codemason_types::Role;

use crate::test_spec_impl_failed_turn::{Fault, Run};

/// How the prompt of autopilot starts.
const CONTINUE: &str = "Continue working on the task.";

/// What `s` was sent, in order.
fn sent(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages
        .filter(|m| m.role == Role::User)
        .map(|m| m.text_content())
        .collect()
}

/// How many prompts autopilot sent to `s`.
fn continued(run: &Run) -> usize {
    let sent = sent(run);
    sent.iter().filter(|p| p.starts_with(CONTINUE)).count()
}

/// The polls of a housekeeping pass that can send autopilot's prompt.
async fn poll(run: &mut Run) {
    app::poll_autopilot_continue_for_tests(&mut run.app);
    run.app.poll_background_sessions().await;
}

/// Hands the app every event, with a poll after each, until no turn of `s` runs
/// and none came for a while, or autopilot has sent a prompt.
async fn drive(run: &mut Run) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while continued(run) == 0 {
        assert!(Instant::now() < deadline, "the turn ends");
        match tokio::time::timeout(Duration::from_millis(500), run.bus.recv()).await {
            Ok(event) => run.app.handle_event(event.expect("an event")).await,
            Err(_) if run.view().is_processing => {}
            Err(_) => return,
        }
        poll(run).await;
    }
}

/// A run in a session with autopilot on, whose turns have `fault`.
async fn on_autopilot(fault: Fault, parallel: bool) -> Run {
    let mut run = Box::pin(Run::new(fault, parallel)).await;
    run.app.execute_slash_command("/autopilot on").await;
    assert!(run.app.session.autopilot_enabled);
    run
}

/// Pauses a run by each of `faults`, alone and as a group, focused and in the
/// background, with and without a prompt that autopilot had scheduled before.
/// Autopilot must send nothing. Every case is reported.
async fn leaves_alone(faults: &[Fault]) {
    let mut wrong = Vec::new();
    for &fault in faults {
        for bits in 0..8 {
            let [parallel, in_background, scheduled] = [1, 2, 4].map(|bit| bits & bit != 0);
            let case = format!(
                "{fault:?}, parallel: {parallel}, in background: {in_background}, \
                 scheduled: {scheduled}"
            );
            let mut run = Box::pin(on_autopilot(fault, parallel)).await;
            let plan = run.plan();
            run.dispatch();
            if in_background {
                run.app.switch_to_session("other").expect("leave it");
            }
            if fault == Fault::AcpHangs {
                run.stop_while_it_replies().await;
            }
            if scheduled {
                // The turn before this one ended in the same pass.
                run.settle().await;
                schedule(&mut run);
            }
            drive(&mut run).await;
            poll(&mut run).await;
            let paused = catch_unwind(AssertUnwindSafe(|| run.assert_paused(&plan, &case)));
            if paused.is_err() || continued(&run) != 0 || !run.view().autopilot_enabled {
                wrong.push(format!("{case}: autopilot sent {}", continued(&run)));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Autopilot has a prompt for `s` that has not been sent.
fn schedule(run: &mut Run) {
    let text = Some(CONTINUE.to_string());
    if run.app.session.session_id.as_deref() == Some("s") {
        run.app.session.autopilot_pending_continue = text;
    } else {
        let at = run.app.background.position("s").expect("s is open");
        let view = run.app.background.view_mut_for_test(at);
        view.autopilot_pending_continue = text;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_run_after_a_failed_turn_alone() {
    Box::pin(leaves_alone(&[Fault::Client, Fault::Remote, Fault::Acp])).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_stopped_run_alone() {
    Box::pin(leaves_alone(&[Fault::AcpHangs])).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_run_after_a_cut_off_turn_alone() {
    Box::pin(leaves_alone(&[Fault::Steps, Fault::Length, Fault::Silent])).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_run_after_a_cut_off_remote_turn_alone() {
    Box::pin(leaves_alone(&[Fault::RemoteSteps, Fault::RemoteLength])).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_run_after_a_cut_off_acp_turn_alone() {
    Box::pin(leaves_alone(&[Fault::AcpSteps, Fault::AcpLength])).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_leaves_a_run_after_a_blocked_reply_alone() {
    Box::pin(leaves_alone(&[
        Fault::Blocked,
        Fault::RemoteBlocked,
        Fault::AcpRefuses,
    ]))
    .await;
}

/// The run goes on with the prompt of the user, and once it is done autopilot
/// takes up its work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_goes_on_after_the_user_has_continued_the_run() {
    let mut wrong = Vec::new();
    for fault in [
        Fault::Client,
        Fault::Remote,
        Fault::Acp,
        Fault::Steps,
        Fault::Blocked,
    ] {
        for parallel in [false, true] {
            let mut run = Box::pin(on_autopilot(fault, parallel)).await;
            run.dispatch();
            drive(&mut run).await;
            run.type_go_on().await;
            drive(&mut run).await;
            let sent = sent(&run);
            let ends: Vec<bool> = [("go on", 1), ("T-003", 3), (CONTINUE, 4)]
                .map(|(text, at)| sent.get(at).is_some_and(|p| p.contains(text)))
                .to_vec();
            let done = run.view().spec_impl_state.is_none();
            let again = sent.first() == sent.get(2);
            if sent.len() != 5 || !again || ends.contains(&false) || !done {
                wrong.push(format!("{fault:?}, parallel: {parallel}: {sent:#?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A prompt that the user had queued continues the run as a typed one does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_prompt_continues_the_run_on_autopilot() {
    let mut run = Box::pin(on_autopilot(Fault::Length, false)).await;
    run.dispatch();
    run.app.session.input_queue.push_back(QueuedInput {
        text: "go on".to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    });
    loop {
        let event = run.bus.recv().await.expect("an event");
        let ended = matches!(event, Event::MessageEnd { .. });
        if ended {
            // The turn of the queued prompt starts with this event.
            run.configure(Fault::None);
        }
        run.app.handle_event(event).await;
        poll(&mut run).await;
        if ended {
            break;
        }
    }
    drive(&mut run).await;
    let sent = sent(&run);
    assert_eq!(sent.len(), 5, "{sent:#?}");
    assert_eq!(sent[1], "go on");
    assert_eq!(sent[2], sent[0], "its task once more");
    assert!(sent[3].contains("T-003"), "{sent:#?}");
    assert!(sent[4].starts_with(CONTINUE), "{sent:#?}");
}

/// The pause neither switches autopilot off nor gives it more time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_run_changes_neither_the_state_nor_the_time_limit_of_autopilot() {
    for (limit, on) in [(3600, true), (0, false)] {
        let mut run = Box::pin(on_autopilot(Fault::Steps, false)).await;
        run.app.session.autopilot_time_limit_secs = Some(limit);
        let started = run.app.session.autopilot_started_at;
        run.dispatch();
        drive(&mut run).await;
        let view = run.view();
        assert_eq!(view.autopilot_enabled, on, "limit: {limit}");
        assert_eq!(view.autopilot_time_limit_secs, Some(limit));
        let expected = if on { started } else { None };
        assert_eq!(view.autopilot_started_at, expected, "limit: {limit}");
        assert_eq!(continued(&run), 0, "limit: {limit}");
        // Autopilot does not claim to be at work.
        let status = &run.app.status;
        let expected = if on {
            status_text::READY
        } else {
            status_text::AUTOPILOT_TIME_LIMIT
        };
        assert_eq!(status, expected, "limit: {limit}");
    }
}

/// Only a paused run holds autopilot back, not a run as such.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_with_a_run_that_is_not_paused_is_unchanged() {
    let mut run = Box::pin(on_autopilot(Fault::None, false)).await;
    run.app.session.is_processing = false;
    assert!(run.view().spec_impl_state.is_some());
    schedule(&mut run);
    poll(&mut run).await;
    assert_eq!(continued(&run), 1);
}

/// Without a spec run autopilot goes on after such turns, as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopilot_without_a_spec_run_is_unchanged() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Remote, Fault::Acp, Fault::Steps] {
        for in_background in [false, true] {
            let mut run = Box::pin(on_autopilot(fault, false)).await;
            run.app.session.spec_impl_state = None;
            run.dispatch_prompt("go");
            if in_background {
                run.app.switch_to_session("other").expect("leave it");
            }
            drive(&mut run).await;
            if continued(&run) != 1 {
                wrong.push(format!("{fault:?}, in background: {in_background}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

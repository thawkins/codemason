//! The user presses Stop when the reply is just about to end: the turn reports
//! a normal end, and nothing may start after it, as after any stop.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`.
//! Whatever an end starts has been sent once the app has handled that event.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use codemason_agent::event::{CutOff, Event, FinishReason};
use codemason_app_core::app::{
    self, ConfiguredProvider, MessageOrigin, ProviderSource, QueuedInput,
};
use codemason_app_core::session_map::Work;
use codemason_app_core::status_text;
use codemason_types::Role;

use crate::test_session_map::{ALL, fresh, session};
use crate::test_spec_impl_failed_turn::{Fault, Run};

/// Hands the app every event up to the end of the turn that runs, with `before`
/// done just before that end is handled. Returns the reason of that end.
async fn end_after(run: &mut Run, before: impl FnOnce(&mut Run)) -> FinishReason {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(60), run.bus.recv()).await;
        let event = event.expect("it ends").expect("an event");
        if let Event::MessageEnd { reason, .. } = &event {
            let reason = reason.clone();
            before(run);
            run.app.handle_event(event).await;
            return reason;
        }
        run.app.handle_event(event).await;
    }
}

/// The user stops the turn of `s`.
fn stop(run: &mut Run) {
    let flag = run.view().cancel_flag.as_ref().expect("a turn runs");
    flag.store(true, Ordering::Relaxed);
}

/// Ends the turn that runs with a Stop that comes too late for its reply.
async fn stop_at_the_end(run: &mut Run) {
    let reason = end_after(run, stop).await;
    assert_ne!(reason, FinishReason::Cancelled, "the reply was done");
}

/// The turn of `s` counts as stopped, and no other has been sent.
fn assert_stopped(run: &Run, prompts: usize, case: &str) {
    let view = run.view();
    assert!(!view.is_processing, "{case}: nothing runs");
    assert!(view.cancel_flag.is_none(), "{case}: nothing is sent");
    assert_eq!(run.prompts(), prompts, "{case}");
    assert!(view.agent_halted, "{case}: halted");
}

/// A session with no spec run in which a turn has just been sent.
async fn plain_turn() -> Run {
    let mut run = Box::pin(Run::new(Fault::None, false)).await;
    run.app.session.spec_impl_state = None;
    run.dispatch_prompt("go");
    run
}

fn transcript(run: &Run) -> String {
    let messages = run.view().messages.iter();
    messages.map(|m| m.text_content() + "\n").collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_end_of_the_reply_pauses_the_run() {
    // A reply that is cut off just then is stopped too, not cut off.
    for fault in [Fault::None, Fault::Length] {
        for (parallel, in_background) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            let case = format!("{fault:?}, parallel: {parallel}, in background: {in_background}");
            let mut run = Box::pin(Run::new(fault, parallel)).await;
            let plan = run.plan();
            run.dispatch();
            if in_background {
                run.app.switch_to_session("other").expect("leave it");
            }
            stop_at_the_end(&mut run).await;
            assert_stopped(&run, 1, &case);
            run.assert_paused(&plan, &case);
            assert!(
                !transcript(&run).contains("Paused at"),
                "{case}: as after a stop"
            );
            if !in_background {
                assert_eq!(run.app.status, status_text::HALTED, "{case}");
            }

            // The next prompt sends the task once more.
            if in_background {
                run.app.switch_to_session("s").expect("open it");
            }
            run.type_go_on().await;
            end_after(&mut run, |_| {}).await;
            assert_eq!(run.plan(), plan, "{case}: nothing is done yet");
            let messages = run.view().messages.iter();
            let sent: Vec<_> = messages
                .filter(|m| m.role == Role::User)
                .map(|m| m.text_content())
                .collect();
            assert_eq!(sent.len(), 3, "{case}: {sent:?}");
            assert_eq!(sent[2], sent[0], "{case}");
        }
    }
}

/// The turn has reported an error before, and fails: it was stopped all the
/// same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_end_of_a_failed_turn_is_a_stop() {
    let mut run = Box::pin(Run::new(Fault::Client, false)).await;
    let plan = run.plan();
    run.dispatch();
    let event = loop {
        let event = tokio::time::timeout(Duration::from_secs(60), run.bus.recv()).await;
        let event = event.expect("it fails").expect("an event");
        if matches!(event, Event::AgentError { .. }) {
            break event;
        }
        run.app.handle_event(event).await;
    };
    stop(&mut run);
    run.app.handle_event(event).await;
    end_after(&mut run, |_| {}).await;
    assert_stopped(&run, 1, "failed");
    run.assert_paused(&plan, "failed");
    let map = fresh(&mut run.app, ALL);
    assert_ne!(session(&map, "s").work, Work::Failed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_end_of_the_reply_holds_autopilot_back() {
    let mut run = plain_turn().await;
    run.app.execute_slash_command("/autopilot on").await;
    stop_at_the_end(&mut run).await;
    assert_eq!(run.view().autopilot_pending_continue, None);
    app::poll_autopilot_continue_for_tests(&mut run.app);
    assert_stopped(&run, 1, "autopilot");
    assert!(run.view().autopilot_enabled, "as after any stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_end_of_the_reply_creates_no_spec() {
    let mut run = plain_turn().await;
    run.app.session.pending_reverse_create = Some("copy".to_string());
    stop_at_the_end(&mut run).await;
    assert_stopped(&run, 1, "reverse");
    assert_eq!(run.view().pending_reverse_create, None, "it is dropped");
    let text = transcript(&run);
    assert!(!text.contains("/spec create"), "{text}");
}

/// The agent has asked for the plan agent, which would start next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_starts_no_plan_agent() {
    for fault in [Fault::None, Fault::AcpHangs] {
        let mut run = Box::pin(Run::new(fault, false)).await;
        run.app.session.spec_impl_state = None;
        run.dispatch_prompt("go");
        run.app.session.pending_plan_task = Some(("plan it".to_string(), String::new()));
        let agent = run.app.session.agent_name.clone();
        if fault == Fault::AcpHangs {
            run.stop_while_it_replies().await;
        } else {
            stop_at_the_end(&mut run).await;
        }
        assert_stopped(&run, 1, &format!("{fault:?}"));
        assert_eq!(run.view().pending_plan_task, None, "{fault:?}: dropped");
        assert_eq!(run.view().agent_name, agent, "{fault:?}");
    }
}

/// The queue waits after a stop, unless `Next` was what stopped the turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_end_of_the_reply_holds_the_queue() {
    for next in [false, true] {
        let mut run = plain_turn().await;
        run.app.session.input_queue.push_back(QueuedInput {
            text: "later".to_string(),
            image_paths: Vec::new(),
            origin: MessageOrigin::User,
        });
        run.app.configured_provider = Some(ConfiguredProvider {
            id: "ollama".to_string(),
            name: "Scripted".to_string(),
            source: ProviderSource::Database,
        });
        end_after(&mut run, |run| {
            stop(run);
            run.app.session.queue_next_pending = next;
        })
        .await;
        if next {
            assert_eq!(run.prompts(), 2, "the entry is sent");
            assert!(run.view().input_queue.is_empty());
        } else {
            assert_stopped(&run, 1, "queue");
            assert_eq!(run.view().input_queue.len(), 1, "it waits");
        }
    }
}

/// A stopped turn that ends with its error alone, with the Stop before the error
/// or after it: the queue waits as after any stop, and the run stays paused. The
/// `MessageEnd` that comes late after all, of a turn that was cut off or not, does
/// not take the Stop back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_holds_the_queue_when_the_turn_ends_with_its_error_alone() {
    for stop_first in [true, false] {
        for (next, late) in [false, true].into_iter().flat_map(|next| {
            // Whether it was cut off, if its end comes late.
            [None, Some(false), Some(true)].map(|late| (next, late))
        }) {
            let case = format!("stop first: {stop_first}, next: {next}, late: {late:?}");
            let mut run = Box::pin(Run::new(Fault::AcpHangs, false)).await;
            let plan = run.plan();
            run.app.configured_provider = Some(ConfiguredProvider {
                id: "ollama".to_string(),
                name: "Scripted".to_string(),
                source: ProviderSource::Database,
            });
            let flag = Arc::new(AtomicBool::new(false));
            run.app.session.cancel_flag = Some(Arc::clone(&flag));
            run.app.session.is_processing = true;
            run.app.session.input_queue.push_back(QueuedInput {
                text: "later".to_string(),
                image_paths: Vec::new(),
                origin: MessageOrigin::User,
            });
            let error = Event::AgentError {
                session_id: "s".to_string(),
                error: "HTTP 401".to_string(),
            };
            if !stop_first {
                run.app.handle_event(error.clone()).await;
            }
            stop(&mut run);
            run.app.session.queue_next_pending = next;
            // The task of the turn is over.
            drop(flag);
            if stop_first {
                run.app.handle_event(error).await;
            }
            for _ in 0..2 {
                run.app.resume_queue_after_focus().await;
                run.app.resume_queue_after_compaction().await;
            }
            let message = || ("s".to_string(), "late".to_string());
            if late == Some(true) {
                let (session_id, message_id) = message();
                let cut_off = Event::TurnCutOff {
                    session_id,
                    message_id,
                    cause: CutOff::StepLimit,
                };
                run.app.handle_event(cut_off).await;
            }
            if late.is_some() {
                let (session_id, message_id) = message();
                let end = Event::MessageEnd {
                    session_id,
                    message_id,
                    reason: FinishReason::Stop,
                };
                run.app.handle_event(end).await;
            }
            let rank = run.view().spec_impl_state.as_ref().map(|r| r.current_rank);
            assert_eq!(rank, Some(2), "{case}: the run stays");
            assert_eq!(run.plan(), plan, "{case}");
            let text = transcript(&run);
            assert!(!text.contains("Paused at"), "{case}: {text}");
            if next {
                assert_eq!(run.view().last_prompt, "later", "{case}: it is sent");
                assert_eq!(run.prompts(), 1, "{case}: once");
                assert!(run.view().input_queue.is_empty(), "{case}");
            } else {
                assert_stopped(&run, 0, &case);
                assert_eq!(run.view().input_queue.len(), 1, "{case}: it waits");
                let map = fresh(&mut run.app, ALL);
                assert_ne!(session(&map, "s").work, Work::Failed, "{case}");
            }
        }
    }
}

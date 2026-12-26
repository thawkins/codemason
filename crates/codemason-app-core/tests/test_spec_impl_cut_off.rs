//! A turn that was cut off, by its limit of steps or by the length of the
//! reply, never completes a task of a `/spec impl` run: the run is paused at the
//! task until the user goes on.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use codemason_agent::event::{Event, FinishReason};
use codemason_app_core::session_map::Work;
use codemason_types::Role;

use crate::test_session_map::{ALL, fresh, session};
use crate::test_spec_impl_failed_turn::{Fault, Run};

/// Every way in which a turn is cut off, with what the transcript says of it.
const CUTS: [(Fault, &str); 7] = [
    (Fault::Steps, STEPS),
    (Fault::Length, LENGTH),
    (Fault::Silent, LENGTH),
    (Fault::RemoteSteps, STEPS),
    (Fault::RemoteLength, LENGTH),
    (Fault::AcpSteps, STEPS),
    (Fault::AcpLength, LENGTH),
];
const STEPS: &str = "reached its limit of steps";
const LENGTH: &str = "reply was cut off";

/// Runs the current task of a run whose turns are cut off by `fault`.
async fn cut_off(fault: Fault, parallel: bool, in_background: bool) -> Run {
    let mut run = Run::new(fault, parallel).await;
    run.dispatch();
    if in_background {
        run.app.switch_to_session("other").expect("leave it");
    }
    run.settle().await;
    run
}

/// The messages of the app about the run in the transcript of `s`.
fn reports(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| {
            let text = m.text_content();
            let reports = text.split("From: /spec impl\n\n").skip(1);
            reports.map(String::from).collect::<Vec<_>>()
        })
        .collect()
}

/// Marks T-002 as `status` in PLAN.md, as the agent does with its tool.
fn agent_marks(run: &Run, status: &str) -> String {
    let old = "| T-002 | [P] Build the renderer | FR-001 | S | High | pending |";
    let new = old.replace("pending", status);
    let plan = run.plan();
    assert!(plan.contains(old), "{plan}");
    let plan = plan.replace(old, &new);
    std::fs::write(&run.plan, &plan).expect("PLAN.md");
    plan
}

async fn pauses(fault: Fault, cause: &str) {
    for parallel in [false, true] {
        for in_background in [false, true] {
            let case = format!("{fault:?}, parallel: {parallel}, in background: {in_background}");
            let plan = Box::pin(Run::new(Fault::None, parallel)).await.plan();
            let mut run = Box::pin(cut_off(fault, parallel, in_background)).await;
            run.assert_paused(&plan, &case);
            let reports = reports(&run);
            assert_eq!(reports.len(), 1, "{case}: {reports:?}");
            let tasks = if parallel { "T-001, T-002" } else { "T-002" };
            for part in [tasks, cause, "Send a prompt to continue the run."] {
                assert!(reports[0].contains(part), "{case}: {part}: {reports:?}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_at_its_step_limit_never_completes_a_spec_task() {
    pauses(Fault::Steps, STEPS).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_reply_never_completes_a_spec_task() {
    pauses(Fault::Length, LENGTH).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_stops_silently_never_completes_a_spec_task() {
    pauses(Fault::Silent, LENGTH).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_turn_at_its_step_limit_never_completes_a_spec_task() {
    pauses(Fault::RemoteSteps, STEPS).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_remote_reply_never_completes_a_spec_task() {
    pauses(Fault::RemoteLength, LENGTH).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acp_turn_at_its_step_limit_never_completes_a_spec_task() {
    pauses(Fault::AcpSteps, STEPS).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_acp_reply_never_completes_a_spec_task() {
    pauses(Fault::AcpLength, LENGTH).await;
}

/// The reason alone does not tell a turn at its step limit, nor one of an ACP
/// agent that was cut off, from one that ended well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reason_with_which_each_turn_ends() {
    for (fault, expected) in [
        (Fault::Steps, FinishReason::ToolUse),
        (Fault::Completes, FinishReason::ToolUse),
        (Fault::Length, FinishReason::Length),
        (Fault::Silent, FinishReason::Truncation),
        (Fault::RemoteSteps, FinishReason::ToolUse),
        (Fault::RemoteLength, FinishReason::Length),
        (Fault::AcpSteps, FinishReason::Stop),
        (Fault::AcpLength, FinishReason::Stop),
    ] {
        let mut run = Box::pin(Run::new(fault, false)).await;
        run.app.session.spec_impl_state = None;
        run.dispatch_prompt("go");
        let end = async {
            loop {
                if let Event::MessageEnd { reason, .. } = run.bus.recv().await.expect("an event") {
                    return reason;
                }
            }
        };
        let limit = std::time::Duration::from_secs(60);
        let reason = tokio::time::timeout(limit, end).await.expect("it ends");
        assert_eq!(reason, expected, "{fault:?}");
    }
}

/// The step limit reports an error, as it always did; nothing else fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_turn_is_no_failure_of_the_session() {
    for (fault, _) in CUTS {
        let reports_error = matches!(fault, Fault::Steps | Fault::RemoteSteps);
        let expected = if reports_error {
            Work::Failed
        } else {
            Work::Idle
        };
        let mut run = Box::pin(cut_off(fault, false, false)).await;
        let map = fresh(&mut run.app, ALL);
        assert_eq!(session(&map, "s").work, expected, "{fault:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_spec_run_can_be_continued() {
    for (fault, _) in CUTS {
        for parallel in [false, true] {
            let case = format!("{fault:?}, parallel: {parallel}");
            let mut run = Box::pin(cut_off(fault, parallel, false)).await;
            assert_eq!(run.prompts(), 1, "{case}: it waits");
            run.go_on().await;
            let plan = run.plan();
            let done = if parallel { 3 } else { 2 };
            assert_eq!(
                plan.matches("| completed (").count(),
                done,
                "{case}: {plan}"
            );
            assert!(run.app.session.spec_impl_state.is_none(), "{case}");
            assert_eq!(run.prompts(), 3, "{case}: the group, `go on`, task 3");
        }
    }
}

/// A cut-off does not undo what the agent did before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_agent_completed_before_the_cut_stays_completed() {
    for (fault, _) in CUTS {
        let mut run = Box::pin(Run::new(fault, false)).await;
        run.dispatch();
        let marked = agent_marks(&run, "completed");
        run.settle().await;
        run.assert_paused(&marked, &format!("{fault:?}"));

        run.go_on().await;
        let prompts: Vec<String> = run
            .view()
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .map(|m| m.text_content())
            .collect();
        assert_eq!(prompts.len(), 3, "{fault:?}: task 2, `go on`, task 3");
        assert!(prompts[2].contains("T-003"), "{fault:?}: {}", prompts[2]);
        assert!(run.app.session.spec_impl_state.is_none(), "{fault:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_agent_blocked_before_the_cut_stays_blocked() {
    for (fault, _) in CUTS {
        let mut run = Box::pin(Run::new(fault, false)).await;
        run.dispatch();
        let marked = agent_marks(&run, "blocked");
        run.settle().await;
        run.assert_paused(&marked, &format!("{fault:?}"));

        // Then it stops there, as any run at a blocked task.
        run.go_on().await;
        assert_eq!(run.plan(), marked, "{fault:?}");
        assert!(run.app.session.spec_impl_state.is_none(), "{fault:?}");
        assert_eq!(run.prompts(), 2, "{fault:?}: task 2, `go on`");
    }
}

//! A turn that was cut off, by its limit of steps or by the length of the
//! reply, or whose reply was blocked or refused, never completes a task of a
//! `/spec impl` run: the run is paused at the task until the user goes on.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::panic::AssertUnwindSafe;

use codemason_agent::event::{CutOff, Event, FinishReason};
use codemason_app_core::app::{ConfiguredProvider, MessageOrigin, ProviderSource, QueuedInput};
use codemason_app_core::session_map::Work;
use codemason_app_core::status_text::{
    SPEC_RUN_GOES_ON, spec_run_cut_off, spec_run_paused, spec_run_stops_at,
};
use codemason_types::Role;
use futures::FutureExt;

use crate::test_session_map::{ALL, fresh, session, turn_ends, turn_starts};
use crate::test_spec_impl_failed_turn::{Fault, Run};

/// Every way in which a turn is cut off, with what the transcript says of it.
const CUTS: [(Fault, &str); 12] = [
    (Fault::Steps, STEPS),
    (Fault::Length, LENGTH),
    (Fault::Window, WINDOW),
    (Fault::Silent, LENGTH),
    (Fault::RemoteSteps, STEPS),
    (Fault::RemoteLength, LENGTH),
    (Fault::RemoteWindow, WINDOW),
    (Fault::AcpSteps, STEPS),
    (Fault::AcpLength, LENGTH),
    (Fault::Blocked, BLOCKED),
    (Fault::RemoteBlocked, BLOCKED),
    (Fault::AcpRefuses, BLOCKED),
];
const STEPS: &str = spec_run_cut_off(CutOff::StepLimit);
const LENGTH: &str = spec_run_cut_off(CutOff::ReplyLength);
const WINDOW: &str = spec_run_cut_off(CutOff::ContextWindow);
const BLOCKED: &str = spec_run_cut_off(CutOff::Blocked);

/// Runs `check` on each of `cases`, and reports every case that failed.
async fn each<T: std::fmt::Debug>(cases: impl IntoIterator<Item = T>, check: impl AsyncFn(&T)) {
    let mut failed = Vec::new();
    for case in cases {
        let check = AssertUnwindSafe(Box::pin(check(&case)));
        if check.catch_unwind().await.is_err() {
            failed.push(case);
        }
    }
    assert!(failed.is_empty(), "failed, see above: {failed:#?}");
}

/// Every pair of a turn that is cut off and whether it runs a group.
fn cuts_and_groups() -> impl Iterator<Item = (Fault, bool)> {
    let faults = CUTS.into_iter().map(|(fault, _)| fault);
    faults.flat_map(|fault| [(fault, false), (fault, true)])
}

/// Runs the current task of a run whose turns are cut off by `fault`.
async fn cut_off(fault: Fault, parallel: bool, in_background: bool) -> Run {
    let mut run = Box::pin(Run::new(fault, parallel)).await;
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
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    each(cases, async |&(parallel, in_background)| {
        let case = format!("{fault:?}, parallel: {parallel}, in background: {in_background}");
        let plan = Box::pin(Run::new(Fault::None, parallel)).await.plan();
        let mut run = Box::pin(cut_off(fault, parallel, in_background)).await;
        run.assert_paused(&plan, &case);
        let reports = reports(&run);
        assert_eq!(reports.len(), 1, "{case}: {reports:?}");
        let tasks = if parallel { "T-001, T-002" } else { "T-002" };
        for part in [tasks, cause, SPEC_RUN_GOES_ON] {
            assert!(reports[0].contains(part), "{case}: {part}: {reports:?}");
        }
        for other in [STEPS, LENGTH, WINDOW, BLOCKED] {
            let named = reports[0].contains(other);
            assert_eq!(named, other == cause, "{case}: {other}: {reports:?}");
        }
    })
    .await;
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
async fn a_reply_in_a_full_window_never_completes_a_spec_task() {
    pauses(Fault::Window, WINDOW).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_reply_in_a_full_window_never_completes_a_spec_task() {
    pauses(Fault::RemoteWindow, WINDOW).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_reply_never_completes_a_spec_task() {
    pauses(Fault::Blocked, BLOCKED).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_remote_reply_never_completes_a_spec_task() {
    pauses(Fault::RemoteBlocked, BLOCKED).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_of_an_acp_agent_never_completes_a_spec_task() {
    pauses(Fault::AcpRefuses, BLOCKED).await;
}

/// The last reply that the step limit allows can be a blocked one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_reply_at_the_step_limit_names_one_cause() {
    let mut run = Box::pin(Run::new(Fault::None, false)).await;
    let plan = run.plan();
    turn_starts(&mut run.app, "s").await;
    let limit = Event::TurnCutOff {
        session_id: "s".to_string(),
        message_id: "m-1".to_string(),
        cause: CutOff::StepLimit,
    };
    run.app.handle_event(limit).await;
    turn_ends(&mut run.app, "s", FinishReason::ContentFilter).await;
    assert_eq!(run.plan(), plan);
    assert_eq!(run.prompts(), 0, "no other task is sent");
    let reports = reports(&run);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].contains(BLOCKED), "{reports:?}");
    assert!(!reports[0].contains(STEPS), "{reports:?}");
}

/// The line names the tasks that are not completed, and says that a prompt
/// continues the run only where it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_line_of_a_pause_goes_by_the_marks_of_the_agent() {
    let marks = [
        ("completed", false, &[][..], true),
        ("completed", true, &["T-001"][..], true),
        ("blocked", false, &["T-002"][..], false),
        ("blocked", true, &["T-001", "T-002"][..], false),
        ("in_progress", true, &["T-001", "T-002"][..], true),
    ];
    let cases = marks
        .into_iter()
        .flat_map(|mark| [false, true].map(|in_background| (mark, in_background)));
    each(cases, async |&(mark, in_background)| {
        let (status, parallel, open, goes_on) = mark;
        let start = spec_run_paused(open);
        let mut run = Box::pin(Run::new(Fault::Length, parallel)).await;
        run.dispatch();
        let marked = agent_marks(&run, status);
        if in_background {
            run.app.switch_to_session("other").expect("leave it");
        }
        run.settle().await;
        run.assert_paused(&marked, status);
        let reports = reports(&run);
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(reports[0].contains(&start), "{start}: {reports:?}");
        assert_eq!(
            reports[0].contains(SPEC_RUN_GOES_ON),
            goes_on,
            "{reports:?}"
        );
        let blocked = reports[0].contains(&spec_run_stops_at("T-002"));
        assert_eq!(blocked, !goes_on, "{reports:?}");
    })
    .await;
}

/// Without its files nothing is known of the tasks: the line names them all,
/// and the next good turn ends the run and says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_whose_spec_cannot_be_read_names_every_task() {
    let mut run = Box::pin(Run::new(Fault::Length, true)).await;
    run.dispatch();
    let spec = run.plan.parent().expect("the folder of the spec");
    std::fs::remove_dir_all(spec).expect("remove the spec");
    run.settle().await;
    let paused = reports(&run);
    assert_eq!(paused.len(), 1, "{paused:?}");
    let start = spec_run_paused(&["T-001", "T-002"]);
    for part in [start.as_str(), LENGTH, SPEC_RUN_GOES_ON] {
        assert!(paused[0].contains(part), "{part}: {paused:?}");
    }
    assert!(run.view().spec_impl_state.is_some(), "the run stays");
    assert_eq!(run.prompts(), 1, "no other task is sent");

    run.go_on().await;
    assert!(run.view().spec_impl_state.is_none(), "the run ends");
    let ended = reports(&run);
    assert_eq!(ended.len(), 2, "{ended:?}");
    assert!(ended[1].contains("Failed to read spec"), "{ended:?}");
}

/// The reason alone does not tell a turn at its step limit, nor one of an ACP
/// agent that was cut off, from one that ended well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reason_with_which_each_turn_ends() {
    let cases = [
        (Fault::Steps, FinishReason::ToolUse),
        (Fault::Completes, FinishReason::ToolUse),
        (Fault::Length, FinishReason::Length),
        (Fault::Window, FinishReason::ContextWindow),
        (Fault::Silent, FinishReason::Truncation),
        (Fault::RemoteSteps, FinishReason::ToolUse),
        (Fault::RemoteLength, FinishReason::Length),
        (Fault::RemoteWindow, FinishReason::ContextWindow),
        (Fault::AcpSteps, FinishReason::Stop),
        (Fault::AcpLength, FinishReason::Stop),
        (Fault::Blocked, FinishReason::ContentFilter),
        (Fault::RemoteBlocked, FinishReason::ContentFilter),
        (Fault::AcpRefuses, FinishReason::Stop),
    ];
    each(cases, async |(fault, expected)| {
        let mut run = Box::pin(Run::new(*fault, false)).await;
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
        assert_eq!(reason, *expected, "{fault:?}");
    })
    .await;
}

/// The step limit reports an error, as it always did; nothing else fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_turn_is_no_failure_of_the_session() {
    each(CUTS, async |&(fault, _)| {
        let reports_error = matches!(fault, Fault::Steps | Fault::RemoteSteps);
        let expected = if reports_error {
            Work::Failed
        } else {
            Work::Idle
        };
        let mut run = Box::pin(cut_off(fault, false, false)).await;
        let map = fresh(&mut run.app, ALL);
        assert_eq!(session(&map, "s").work, expected, "{fault:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_spec_run_can_be_continued() {
    each(cuts_and_groups(), async |&(fault, parallel)| {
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
        assert_eq!(run.prompts(), 4, "{case}: the group twice, task 3");
    })
    .await;
}

/// A cut-off does not undo what the agent did before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_agent_completed_before_the_cut_stays_completed() {
    each(CUTS, async |&(fault, _)| {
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
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_agent_blocked_before_the_cut_stays_blocked() {
    each(CUTS, async |&(fault, _)| {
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
    })
    .await;
}

/// The prompts that `s` was sent, in order: that of a task as the task's id.
fn sent(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages
        .filter(|m| m.role == Role::User)
        .map(|m| {
            let text = m.text_content();
            // The first task that the prompt names, also of a group.
            let task = text.strip_prefix("Implement task").and_then(|rest| {
                rest.find("T-0")
                    .map(|at| rest[at..].chars().take(5).collect())
            });
            task.unwrap_or(text)
        })
        .collect()
}

/// Hands the app every event until `s` was sent `count` prompts. The turns that
/// are sent once an event ends another one have the fault `then`.
async fn until_sent(run: &mut Run, count: usize, then: Fault) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while run.prompts() < count {
        let event = tokio::time::timeout_at(deadline, run.bus.recv()).await;
        let event = event
            .unwrap_or_else(|_| panic!("prompt {count} is sent: {:?}", sent(run)))
            .expect("an event");
        if matches!(event, Event::AgentError { .. } | Event::MessageEnd { .. }) {
            run.configure(then);
        }
        run.app.handle_event(event).await;
    }
}

/// One for each way in which a turn does not finish its task: it fails, it is
/// stopped, it is cut off, its reply is blocked.
const PAUSES: [Fault; 6] = [
    Fault::Client,
    Fault::Remote,
    Fault::AcpHangs,
    Fault::Steps,
    Fault::Length,
    Fault::Blocked,
];

/// A run that `fault` has paused, with `queued` waiting since before the pause.
async fn paused_by(fault: Fault, parallel: bool, queued: Option<&str>) -> Run {
    let mut run = Box::pin(Run::new(fault, parallel)).await;
    run.dispatch();
    if let Some(text) = queued {
        run.app.session.input_queue.push_back(QueuedInput {
            text: text.to_string(),
            image_paths: Vec::new(),
            origin: MessageOrigin::User,
        });
        run.app.configured_provider = Some(ConfiguredProvider {
            id: "ollama".to_string(),
            name: "Scripted".to_string(),
            source: ProviderSource::Database,
        });
    }
    if fault == Fault::AcpHangs {
        run.stop_while_it_replies().await;
    } else if queued.is_none() {
        run.settle().await;
    }
    run
}

/// The answer to a question is no work on the task: the task stays open, its
/// prompt is sent once more, and only that turn completes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unrelated_turn_completes_no_task_of_a_paused_run() {
    let cases = PAUSES.into_iter().flat_map(|f| [(f, false), (f, true)]);
    each(cases, async |&(fault, parallel)| {
        let mut run = Box::pin(paused_by(fault, parallel, None)).await;
        let plan = run.plan();
        let task = sent(&run).remove(0);
        run.type_go_on().await;
        until_sent(&mut run, 3, Fault::None).await;
        assert_eq!(sent(&run), [&task, "go on", &task]);
        assert_eq!(run.plan(), plan, "nothing is done yet");

        until_sent(&mut run, 4, Fault::None).await;
        assert_eq!(sent(&run)[3], "T-003");
        run.settle().await;
        assert!(run.view().spec_impl_state.is_none(), "it is finished");
    })
    .await;
}

/// The same for a prompt that was queued before the pause. After a stop the
/// queue waits for the user, who picks `Next`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_prompt_completes_no_task_of_a_paused_run() {
    each(PAUSES, async |&fault| {
        let mut run = Box::pin(paused_by(fault, false, Some("why?"))).await;
        let plan = run.plan();
        if fault == Fault::AcpHangs {
            run.configure(Fault::None);
            run.app.queue_menu_select_next().await;
        }
        until_sent(&mut run, 3, Fault::None).await;
        assert_eq!(sent(&run), ["T-002", "why?", "T-002"]);
        assert_eq!(run.plan(), plan, "nothing is done yet");
    })
    .await;
}

/// The agent marked the task itself, in the turn after the pause: the run goes
/// on with the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_the_agent_completes_after_the_pause_is_not_sent_again() {
    each(PAUSES, async |&fault| {
        let mut run = Box::pin(paused_by(fault, false, None)).await;
        run.type_go_on().await;
        agent_marks(&run, "completed");
        until_sent(&mut run, 3, Fault::None).await;
        assert_eq!(sent(&run), ["T-002", "go on", "T-003"]);
    })
    .await;
}

/// The turn of the prompt that was sent again does not finish the task either:
/// the run is paused as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_can_pause_again_at_the_same_task() {
    each([Fault::Remote, Fault::Length], async |&fault| {
        let mut run = Box::pin(paused_by(fault, false, None)).await;
        let plan = run.plan();
        run.type_go_on().await;
        until_sent(&mut run, 3, fault).await;
        run.settle().await;
        run.type_go_on().await;
        until_sent(&mut run, 5, Fault::None).await;
        assert_eq!(sent(&run), ["T-002", "go on", "T-002", "go on", "T-002"]);
        assert_eq!(run.plan(), plan, "nothing is done yet");
        until_sent(&mut run, 6, Fault::None).await;
        assert_eq!(sent(&run)[5], "T-003");
    })
    .await;
}

/// A turn can break off after its error, with no end of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_whose_turn_had_no_end_is_paused_too() {
    let mut run = Box::pin(Run::new(Fault::None, false)).await;
    let plan = run.plan();
    let error = Event::AgentError {
        session_id: "s".to_string(),
        error: "the disk is full".to_string(),
    };
    run.app.handle_event(error).await;
    run.type_go_on().await;
    until_sent(&mut run, 2, Fault::None).await;
    assert_eq!(sent(&run), ["go on", "T-002"]);
    assert_eq!(run.plan(), plan, "nothing is done yet");
}

//! The wake-ups of Auto-fix wait while the `/spec impl` run of their session is
//! paused: only a prompt of the user continues it. No wake-up is lost.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`. As
//! in the running app, the polls of a housekeeping pass come after the events.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::sync::atomic::Ordering;

use codemason_agent::event::{Event, RequestIdentity};
use codemason_app_core::app::{ConfiguredProvider, MessageOrigin, ProviderSource, QueuedInput};
use codemason_types::Role;

use crate::test_session_map::{bind, watch};
use crate::test_spec_impl_failed_turn::{Fault, Run};

/// A run whose turns have `fault`, in a session that Auto-fix watches.
async fn watched(fault: Fault) -> Run {
    let mut run = Box::pin(Run::new(fault, false)).await;
    let request = bind(&run.app, "s", 7, "work");
    watch(&run.app, &request, "");
    run.app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Scripted".to_string(),
        source: ProviderSource::Database,
    });
    run
}

/// The watcher wakes `s` with `prompt`, for the request that [`watched`] binds.
async fn wake(run: &mut Run, prompt: &str) {
    let event = Event::AutofixTrigger {
        session_id: "s".to_string(),
        kind: "ci".to_string(),
        summary: "CI failed".to_string(),
        prompt: prompt.to_string(),
        request: RequestIdentity {
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "acme/app".to_string(),
            number: 7,
        },
    };
    run.app.handle_event(event).await;
}

/// The polls of a housekeeping pass that look at the queue.
async fn poll(run: &mut Run) {
    run.app.resume_queue_after_focus().await;
    run.app.resume_queue_after_compaction().await;
    run.app.poll_background_sessions().await;
}

/// Hands the app every event, with a housekeeping pass after it, until `s` has
/// been idle for a while.
async fn settle(run: &mut Run) {
    run.settle().await;
    poll(run).await;
    run.settle().await;
}

/// What `s` was sent after the prompt of its first task, in order. The prompt of
/// a task is shortened to `task`.
fn sent(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages
        .filter(|m| m.role == Role::User)
        .skip(1)
        .map(|m| m.text_content())
        .map(|text| {
            if text.contains("T-003") {
                "task".to_string()
            } else {
                text
            }
        })
        .collect()
}

/// The texts in the queue of `s`.
fn queued(run: &Run) -> Vec<&str> {
    let queue = run.view().input_queue.iter();
    queue.map(|entry| entry.text.as_str()).collect()
}

/// The user has queued `text` in the focused session.
fn queue_prompt(run: &mut Run, text: &str) {
    run.app.session.input_queue.push_back(QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    });
}

/// A run that `fault` has paused, with the wake-ups `first` and `second`.
async fn paused_with_two(fault: Fault) -> Run {
    let mut run = watched(fault).await;
    run.dispatch();
    wake(&mut run, "first").await;
    settle(&mut run).await;
    wake(&mut run, "second").await;
    settle(&mut run).await;
    run
}

/// Every cause of a pause, focused and in the background, with a wake-up that
/// came while the turn ran and with one that came in the pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_up_waits_while_the_run_is_paused() {
    let mut wrong = Vec::new();
    for fault in [
        Fault::Client,
        Fault::Remote,
        Fault::Acp,
        Fault::AcpHangs,
        Fault::Steps,
        Fault::Length,
        Fault::Blocked,
        Fault::AcpRefuses,
    ] {
        for in_background in [false, true] {
            for before in [false, true] {
                let mut run = Box::pin(watched(fault)).await;
                let plan = run.plan();
                run.dispatch();
                if in_background {
                    run.app.switch_to_session("other").expect("leave it");
                }
                if before {
                    wake(&mut run, "wake").await;
                }
                if fault == Fault::AcpHangs {
                    run.stop_while_it_replies().await;
                }
                Box::pin(settle(&mut run)).await;
                if !before {
                    wake(&mut run, "wake").await;
                    Box::pin(settle(&mut run)).await;
                }
                let rank = run.view().spec_impl_state.as_ref();
                let stays = rank.is_some_and(|r| r.current_rank == 2) && run.plan() == plan;
                if !sent(&run).is_empty() || queued(&run) != ["wake"] || !stays {
                    wrong.push(format!(
                        "{fault:?}, in background: {in_background}, before: {before}: \
                         sent {:?}, queued {:?}, stays: {stays}",
                        sent(&run),
                        queued(&run)
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// The user pressed Stop, and the turn failed before it saw that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_up_waits_when_a_turn_fails_while_it_is_stopped() {
    let mut run = watched(Fault::Client).await;
    run.dispatch();
    wake(&mut run, "wake").await;
    let flag = run.view().cancel_flag.as_ref().expect("a turn runs");
    flag.store(true, Ordering::Relaxed);
    Box::pin(settle(&mut run)).await;
    assert_eq!(sent(&run), Vec::<String>::new());
    assert_eq!(queued(&run), ["wake"]);
}

/// An error that is not of a turn, as `/update` reports one, ends no pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unrelated_error_does_not_let_a_wake_up_out() {
    let mut run = watched(Fault::AcpHangs).await;
    run.dispatch();
    wake(&mut run, "wake").await;
    run.stop_while_it_replies().await;
    let event = Event::AgentError {
        session_id: "s".to_string(),
        error: "update failed".to_string(),
    };
    run.app.handle_event(event).await;
    Box::pin(settle(&mut run)).await;
    assert_eq!(sent(&run), Vec::<String>::new());
    assert_eq!(queued(&run), ["wake"]);
}

/// A typed prompt continues the run, and the wake-ups go out once it is done,
/// in the order they came.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wake_ups_go_out_in_order_once_the_run_goes_on() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Steps, Fault::Blocked] {
        let mut run = Box::pin(paused_with_two(fault)).await;
        run.type_go_on().await;
        Box::pin(settle(&mut run)).await;
        if sent(&run) != ["go on", "task", "first", "second"] || !queued(&run).is_empty() {
            wrong.push(format!("{fault:?}: {:?}, {:?}", sent(&run), queued(&run)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A prompt that the user had queued goes past the wake-up in front of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_prompt_goes_past_a_waiting_wake_up() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Length] {
        let mut run = Box::pin(watched(fault)).await;
        run.dispatch();
        wake(&mut run, "wake").await;
        queue_prompt(&mut run, "go on");
        // The queued prompt goes out as the turn ends, and all is well again.
        while sent(&run).is_empty() {
            let event = run.bus.recv().await.expect("an event");
            if matches!(event, Event::AgentError { .. } | Event::MessageEnd { .. }) {
                run.configure(Fault::None);
            }
            run.app.handle_event(event).await;
        }
        Box::pin(settle(&mut run)).await;
        if sent(&run) != ["go on", "task", "wake"] {
            wrong.push(format!("{fault:?}: {:?}, {:?}", sent(&run), queued(&run)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The turn that should continue the run ends as the first one did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wake_ups_go_on_waiting_when_the_next_turn_fails_too() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Steps, Fault::Blocked] {
        let mut run = Box::pin(paused_with_two(fault)).await;
        queue_prompt(&mut run, "go on");
        run.app.advance_input_queue().await;
        Box::pin(settle(&mut run)).await;
        if sent(&run) != ["go on"] || queued(&run) != ["first", "second"] {
            wrong.push(format!("{fault:?}: {:?}, {:?}", sent(&run), queued(&run)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The run ends in the pause, with no turn whose end would send the wake-ups.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wake_ups_go_out_when_the_run_ends_in_the_pause() {
    let mut wrong = Vec::new();
    for in_background in [false, true] {
        let mut run = Box::pin(paused_with_two(Fault::Client)).await;
        run.configure(Fault::None);
        let folder = run.plan.parent().expect("spec folder").to_path_buf();
        std::fs::remove_dir_all(folder).expect("remove it");
        run.app.advance_spec_impl();
        assert!(run.view().spec_impl_state.is_none(), "the run has ended");
        if in_background {
            run.app.switch_to_session("other").expect("leave it");
        }
        let awake = run.app.has_pending_work();
        Box::pin(settle(&mut run)).await;
        if !awake || sent(&run) != ["first", "second"] {
            wrong.push(format!(
                "in background: {in_background}: awake: {awake}, {:?}, {:?}",
                sent(&run),
                queued(&run)
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The limit of the queue holds for wake-ups that wait for the run too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_wake_ups_keep_to_the_limit_of_the_queue() {
    let mut run = watched(Fault::Client).await;
    run.app.input_queue_capacity = 1;
    run.dispatch();
    Box::pin(settle(&mut run)).await;
    wake(&mut run, "first").await;
    wake(&mut run, "second").await;
    assert_eq!(queued(&run), ["first"]);
    let status = run.app.autofix_status.get("s").expect("status");
    assert!(status.contains("input queue is full"), "{status}");
}

/// `Next` picks the first entry that may go out, and says when there is none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_does_not_send_a_waiting_wake_up() {
    let mut wrong = Vec::new();
    for by_menu in [false, true] {
        let mut run = Box::pin(paused_with_two(Fault::Client)).await;
        next(&mut run, by_menu).await;
        let status = run.app.status.clone();
        if !sent(&run).is_empty() || !status.contains("paused spec run") {
            wrong.push(format!("menu: {by_menu}: {:?}, {status}", sent(&run)));
        }
        queue_prompt(&mut run, "go on");
        next(&mut run, by_menu).await;
        if sent(&run) != ["go on"] || queued(&run) != ["first", "second"] {
            wrong.push(format!("menu: {by_menu}, with a prompt: {:?}", sent(&run)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The user picks `Next`, in the menu or with the command.
async fn next(run: &mut Run, by_menu: bool) {
    if by_menu {
        run.app.queue_menu_select_next().await;
    } else {
        run.app.execute_slash_command("/queue next").await;
    }
}

/// Only a paused run holds a wake-up back: not a run as such, and not a turn
/// that failed without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_fix_without_a_paused_run_is_unchanged() {
    let mut run = watched(Fault::None).await;
    run.app.session.is_processing = false;
    assert!(run.view().spec_impl_state.is_some());
    wake(&mut run, "wake").await;
    assert_eq!(run.prompts(), 1, "a run that is not paused");
    assert_eq!(queued(&run), [] as [&str; 0]);
    drop(run);

    for before in [false, true] {
        let mut run = Box::pin(watched(Fault::Client)).await;
        run.app.session.spec_impl_state = None;
        run.dispatch_prompt("go");
        if before {
            wake(&mut run, "wake").await;
        }
        Box::pin(settle(&mut run)).await;
        if !before {
            wake(&mut run, "wake").await;
        }
        assert_eq!(sent(&run), ["wake"], "no run, before: {before}");
        assert!(queued(&run).is_empty(), "no run, before: {before}");
    }
}

/// Adds the skill `name` to the project of `run`, `forked` or in the session.
fn add_skill(run: &Run, name: &str, forked: bool) {
    let folder = run.app.cwd_path.join(".agents/skills").join(name);
    std::fs::create_dir_all(&folder).expect("skill folder");
    let fork = if forked { "context: fork\n" } else { "" };
    let pack = format!("---\nname: {name}\ndescription: A pack.\n{fork}---\n\nSay done.\n");
    std::fs::write(folder.join("SKILL.md"), pack).expect("skill");
}

/// A queued command that starts a turn ends the drain: neither the wake-up that
/// it went past nor the prompt behind it starts another turn beside it. Both go
/// out later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_command_that_starts_a_turn_runs_alone() {
    let mut wrong = Vec::new();
    for (command, first, forked) in [
        ("/tiny", "/tiny", false),
        ("/forked", "/forked", true),
        ("/resume", "interrupted", false),
    ] {
        let stops = command == "/resume";
        let fault = if stops {
            Fault::AcpHangs
        } else {
            Fault::Client
        };
        let mut run = Box::pin(watched(fault)).await;
        add_skill(&run, "tiny", false);
        add_skill(&run, "forked", true);
        run.dispatch();
        wake(&mut run, "wake").await;
        if stops {
            run.stop_while_it_replies().await;
        }
        queue_prompt(&mut run, command);
        queue_prompt(&mut run, "later");
        // The next error or end drains the queue, and all is well again.
        if stops {
            run.configure(Fault::None);
            let error = Event::AgentError {
                session_id: "s".to_string(),
                error: "update failed".to_string(),
            };
            run.app.handle_event(error).await;
        }
        while sent(&run).is_empty() {
            let event = run.bus.recv().await.expect("an event");
            if matches!(event, Event::AgentError { .. } | Event::MessageEnd { .. }) {
                run.configure(Fault::None);
            }
            run.app.handle_event(event).await;
        }

        let (now, waiting) = (sent(&run), queued(&run));
        if now.len() != 1 || !now[0].contains(first) || waiting != ["wake", "later"] {
            wrong.push(format!("{command}, at once: {now:?}, {waiting:?}"));
        }
        // Until the queue is empty, or nothing has come for five seconds.
        let mut quiet = 0;
        while quiet < 10 && !(queued(&run).is_empty() && run.view().cancel_flag.is_none()) {
            let wait = std::time::Duration::from_millis(500);
            quiet += 1;
            if let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
                run.app.handle_event(event.expect("an event")).await;
                quiet = 0;
            }
            poll(&mut run).await;
        }
        // A skill in a session of its own does not take the paused run up again.
        let rest: &[&str] = if forked {
            &["later", "task", "wake"]
        } else {
            &["task", "wake", "later"]
        };
        if sent(&run)[1..] != *rest || !queued(&run).is_empty() {
            wrong.push(format!(
                "{command}, later: {:?}, {:?}",
                sent(&run),
                queued(&run)
            ));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// `Next` in the menu stops a turn of the run only for an entry that can go out
/// then: the pause that follows would hold the wake-ups back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_does_not_stop_a_spec_turn_for_a_wake_up() {
    let mut wrong = Vec::new();
    // Is there a run, a prompt of the user, and is the turn stopped?
    for (runs, prompt, stops) in [
        (true, false, false),
        (true, true, true),
        (false, false, true),
    ] {
        let mut run = Box::pin(watched(Fault::AcpHangs)).await;
        run.dispatch();
        if !runs {
            run.app.session.spec_impl_state = None;
        }
        wake(&mut run, "wake").await;
        if prompt {
            queue_prompt(&mut run, "go on");
        }
        next(&mut run, true).await;
        let flag = run.view().cancel_flag.as_ref().expect("a turn runs");
        let stopped = flag.load(Ordering::Relaxed);
        let pending = run.view().queue_next_pending;
        let says = run.app.status.contains("only Auto-fix wake-ups");
        if stopped != stops || pending != stops || says == stops {
            wrong.push(format!(
                "run: {runs}, prompt: {prompt}: stopped: {stopped}, pending: {pending}, {}",
                run.app.status
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A skill that cannot start has no turn whose end would send the entries
/// behind it. On this runtime its task runs only once the test waits, so the
/// file is gone by then.
#[tokio::test]
async fn the_queue_goes_on_after_a_skill_that_cannot_start() {
    let mut run = watched(Fault::None).await;
    run.app.session.is_processing = false;
    add_skill(&run, "tiny", false);
    queue_prompt(&mut run, "/tiny");
    queue_prompt(&mut run, "later");
    run.app.advance_input_queue().await;
    assert_eq!(queued(&run), ["later"]);
    let packs = run.app.cwd_path.join(".agents");
    std::fs::remove_dir_all(packs).expect("remove it");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !queued(&run).is_empty() && tokio::time::Instant::now() < deadline {
        let wait = std::time::Duration::from_millis(500);
        if let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
            run.app.handle_event(event.expect("an event")).await;
        }
    }
    assert_eq!(queued(&run), [] as [&str; 0]);
    assert_eq!(run.view().last_prompt, "later");
}

/// Ends a turn of the run with `fault` while `[wake, entry, "later"]` waits, and
/// lets what goes out then hang. It has to be the only turn, one that Stop
/// reaches, and the run has to be paused as ever. Returns what is wrong.
async fn runs_alone_after(fault: Fault, entry: &str) -> Vec<String> {
    let mut run = Box::pin(watched(fault)).await;
    let plan = run.plan();
    add_skill(&run, "tiny", false);
    add_skill(&run, "forked", true);
    run.dispatch();
    wake(&mut run, "wake").await;
    let stopped = fault == Fault::AcpHangs;
    if stopped {
        run.stop_while_it_replies().await;
    }
    queue_prompt(&mut run, entry);
    queue_prompt(&mut run, "later");
    if stopped {
        // The queue stays after a stop, so an error of something else moves it.
        let error = Event::AgentError {
            session_id: "s".to_string(),
            error: "update failed".to_string(),
        };
        run.app.handle_event(error).await;
    }
    let wait = std::time::Duration::from_millis(700);
    let mut flag = run.view().cancel_flag.clone().filter(|_| stopped);
    // Until nothing comes any more, long after the last event of the old turn.
    while let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
        let event = event.expect("an event");
        if matches!(event, Event::AgentError { .. } | Event::MessageEnd { .. }) {
            run.configure(Fault::AcpHangs);
        }
        run.app.handle_event(event).await;
        poll(&mut run).await;
        if flag.is_none() && !sent(&run).is_empty() {
            flag = run.view().cancel_flag.clone();
        }
    }
    // Without a turn that was stopped, `/resume` has nothing to do.
    let (first, rest): (_, &[&str]) = match entry {
        "/resume" if stopped => ("interrupted", &["wake", "later"]),
        "/resume" => ("later", &["wake"]),
        _ => (entry, &["wake", "later"]),
    };
    let mut wrong = Vec::new();
    let now = sent(&run);
    if now.len() != 1 || !now[0].contains(first) || queued(&run) != *rest {
        wrong.push(format!("sent {now:?}, queued {:?}", queued(&run)));
    }
    let rank = run.view().spec_impl_state.as_ref().map(|r| r.current_rank);
    if rank != Some(2) || run.plan() != plan {
        wrong.push(format!("the run is not where it was: {rank:?}"));
    }
    let messages = run.view().messages.iter();
    let paused = messages
        .filter(|m| m.text_content().contains("Paused"))
        .count();
    let failed = matches!(fault, Fault::Client | Fault::Remote | Fault::Acp);
    if paused != usize::from(!failed && !stopped) {
        wrong.push(format!("says {paused} times that it is paused"));
    }
    // The user presses Stop.
    match (&flag, &run.view().cancel_flag) {
        (Some(flag), Some(now)) if std::sync::Arc::ptr_eq(flag, now) => {
            now.store(true, Ordering::Relaxed);
        }
        (flag, now) => {
            wrong.push(format!("Stop has {now:?} in place of {flag:?}"));
            return wrong;
        }
    }
    while let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
        run.app.handle_event(event.expect("an event")).await;
        poll(&mut run).await;
    }
    // The end of a forked skill is no event.
    poll(&mut run).await;
    if run.view().cancel_flag.is_some() || sent(&run).len() != 1 || queued(&run) != *rest {
        wrong.push(format!(
            "after Stop: runs {}, sent {:?}, queued {:?}",
            run.view().cancel_flag.is_some(),
            sent(&run),
            queued(&run)
        ));
    }
    wrong
}

/// [`runs_alone_after`] for every one of `faults` and every kind of entry.
async fn nothing_runs_beside_the_next_entry(faults: &[Fault]) {
    let mut wrong = Vec::new();
    for fault in faults {
        for entry in ["/tiny", "/forked", "/resume", "go on"] {
            let found = Box::pin(runs_alone_after(*fault, entry)).await;
            wrong.extend(found.iter().map(|w| format!("{fault:?}, {entry}: {w}")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_turn_ends_once_for_the_queue() {
    let faults = [Fault::Client, Fault::Steps, Fault::Length, Fault::Blocked];
    Box::pin(nothing_runs_beside_the_next_entry(&faults)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_turn_ends_once_for_the_queue() {
    let faults = [
        Fault::Remote,
        Fault::RemoteSteps,
        Fault::RemoteLength,
        Fault::RemoteBlocked,
    ];
    Box::pin(nothing_runs_beside_the_next_entry(&faults)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acp_turn_ends_once_for_the_queue() {
    let faults = [
        Fault::Acp,
        Fault::AcpHangs,
        Fault::AcpSteps,
        Fault::AcpLength,
        Fault::AcpRefuses,
    ];
    Box::pin(nothing_runs_beside_the_next_entry(&faults)).await;
}

/// The end of a turn at its limit of steps comes a while after its error: the
/// reply is stored in between. The turn can go on (it holds its flag) or be over
/// when the error is looked at, and the start of the next turn, if one was sent,
/// can come before that end or after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_end_belongs_to_the_turn_that_it_ends() {
    let s = || "s".to_string();
    let mut wrong = Vec::new();
    for (runs, start_first) in [(true, true), (true, false), (false, false)] {
        let mut run = Box::pin(watched(Fault::AcpHangs)).await;
        let old = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        run.app.session.cancel_flag = Some(old.clone());
        let old = runs.then_some(old);
        run.app.session.is_processing = true;
        queue_prompt(&mut run, "go on");
        queue_prompt(&mut run, "later");
        let start = Event::MessageStart {
            session_id: s(),
            message_id: "new".to_string(),
        };
        let error = Event::AgentError {
            session_id: s(),
            error: "Reached maximum steps (2)".to_string(),
        };
        run.app.handle_event(error).await;
        poll(&mut run).await;
        if start_first && run.view().last_prompt == "go on" {
            run.app.handle_event(start.clone()).await;
        }
        let cut_off = Event::TurnCutOff {
            session_id: s(),
            message_id: "old".to_string(),
            cause: codemason_types::event::CutOff::StepLimit,
        };
        run.app.handle_event(cut_off).await;
        drop(old);
        let end = Event::MessageEnd {
            session_id: s(),
            message_id: "old".to_string(),
            reason: codemason_agent::event::FinishReason::ToolUse,
        };
        run.app.handle_event(end).await;
        poll(&mut run).await;
        run.app.handle_event(start).await;
        poll(&mut run).await;
        let view = run.view();
        if queued(&run) != ["later"] || view.last_prompt != "go on" || view.cancel_flag.is_none() {
            wrong.push(format!(
                "runs: {runs}, start first: {start_first}: queued {:?}, Stop: {}",
                queued(&run),
                view.cancel_flag.is_some()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A turn whose prompt cannot be stored has no start and no end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_goes_on_after_a_turn_that_cannot_be_stored() {
    let mut wrong = Vec::new();
    for command in ["/tiny", "/resume"] {
        let mut run = Box::pin(watched(Fault::None)).await;
        run.app.session.is_processing = false;
        run.app.session.spec_impl_state = None;
        run.app.session.agent_halted = true;
        add_skill(&run, "tiny", false);
        run.app.storage.delete_session("s").expect("delete it");
        queue_prompt(&mut run, command);
        queue_prompt(&mut run, "later");
        run.app.advance_input_queue().await;
        let wait = std::time::Duration::from_secs(1);
        while let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
            run.app.handle_event(event.expect("an event")).await;
            poll(&mut run).await;
        }
        if run.view().last_prompt != "later" || !queued(&run).is_empty() {
            wrong.push(format!("{command}: queued {:?}", queued(&run)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A housekeeping pass can see that a forked skill is over before the app has
/// handled what it published. That must not end the next turn.
#[tokio::test]
async fn a_forked_skill_that_cannot_start_ends_once() {
    let mut run = watched(Fault::AcpHangs).await;
    run.app.session.is_processing = false;
    run.app.session.spec_impl_state = None;
    add_skill(&run, "forked", true);
    for text in ["/forked", "go on", "later"] {
        queue_prompt(&mut run, text);
    }
    run.app.advance_input_queue().await;
    let packs = run.app.cwd_path.join(".agents");
    std::fs::remove_dir_all(packs).expect("remove it");
    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        poll(&mut run).await;
    }
    assert_eq!(queued(&run), ["later"]);
    let wait = std::time::Duration::from_millis(700);
    while let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
        run.app.handle_event(event.expect("an event")).await;
        poll(&mut run).await;
    }
    assert_eq!(queued(&run), ["later"]);
    assert!(run.view().cancel_flag.is_some(), "Stop reaches the turn");
    let log = run.view().messages.iter().map(|m| m.text_content());
    assert!(
        log.collect::<String>().contains("skill failed"),
        "it is said"
    );
}

/// `s` has a turn in flight that holds the flag this returns, and the prompts
/// `go on` and `later` in its queue.
fn turn_with_two_prompts(run: &mut Run) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    run.app.session.cancel_flag = Some(flag.clone());
    run.app.session.is_processing = true;
    queue_prompt(run, "go on");
    queue_prompt(run, "later");
    flag
}

/// Reports an error in `s`.
async fn report(run: &mut Run, error: &str) {
    let event = Event::AgentError {
        session_id: "s".to_string(),
        error: error.to_string(),
    };
    run.app.handle_event(event).await;
}

/// Ends the message `old` of `s` well.
async fn end_well(run: &mut Run) {
    let event = Event::MessageEnd {
        session_id: "s".to_string(),
        message_id: "old".to_string(),
        reason: codemason_agent::event::FinishReason::Stop,
    };
    run.app.handle_event(event).await;
}

/// A turn that breaks off after its error, with no end, holds the queue only
/// for as long as it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_goes_on_after_a_turn_without_an_end() {
    let mut run = watched(Fault::AcpHangs).await;
    run.app.session.spec_impl_state = None;
    let flag = turn_with_two_prompts(&mut run);
    report(&mut run, "the disk is full").await;
    poll(&mut run).await;
    assert_eq!(queued(&run), ["go on", "later"], "it still runs");
    drop(flag);
    assert!(run.app.has_pending_work(), "a pass has to look at it");
    poll(&mut run).await;
    assert_eq!(queued(&run), ["later"]);
}

/// The good end of a turn whose error has let the queue go on, and a second
/// error of it: neither starts anything beside the next turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_turn_starts_nothing_beside_the_next_one() {
    let mut run = watched(Fault::AcpHangs).await;
    drop(turn_with_two_prompts(&mut run));
    run.app.session.pending_reverse_create = Some("old".to_string());
    report(&mut run, "a tool timed out").await;
    assert_eq!(run.view().last_prompt, "go on");
    assert_eq!(run.prompts(), 1);
    assert_eq!(run.view().pending_reverse_create, None, "settled");
    // What the next turn waits for is not for the old end to take.
    run.app.session.pending_reverse_create = Some("next".to_string());
    report(&mut run, "once more").await;
    end_well(&mut run).await;
    assert_eq!(run.view().last_prompt, "go on");
    assert_eq!(run.prompts(), 1);
    assert_eq!(queued(&run), ["later"]);
    assert!(run.view().cancel_flag.is_some());
    assert_eq!(run.view().pending_reverse_create.as_deref(), Some("next"));
}

/// The error of a turn in the background is one notification, and its end is no
/// other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_in_the_background_notifies_once() {
    let mut run = watched(Fault::None).await;
    let flag = turn_with_two_prompts(&mut run);
    run.app.session.input_queue.clear();
    run.app.session.spec_impl_state = None;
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
    run.app.switch_to_session("other").expect("leave it");
    report(&mut run, "it failed").await;
    end_well(&mut run).await;
    drop(flag);
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        "failed\n"
    );
}

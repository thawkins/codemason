//! The wake-ups of Auto-fix wait while the `/spec impl` run of their session is
//! paused: only a prompt of the user continues it. No wake-up is lost.
//!
//! The turns go through a real processor, see `test_spec_impl_failed_turn`. As
//! in the running app, the polls of a housekeeping pass come after the events.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use codemason_agent::event::{Event, RequestIdentity};
use codemason_agent::session::working::Working;
use codemason_app_core::app::{ConfiguredProvider, MessageOrigin, ProviderSource, QueuedInput};
use codemason_app_core::status_text;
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

/// How long to wait for what has to come. A turn runs git before its first event,
/// which takes long on a busy machine, so silence alone does not mean that a turn
/// is over.
const LIMIT: Duration = Duration::from_secs(60);

/// Hands the app every event, with a housekeeping pass after it and after each
/// silence, until `is_done` holds and then nothing comes for a while. The turns
/// that are sent after an error or an end hang.
///
/// `is_done` is asked after each pass. It is told whether a turn that was sent
/// after an error or an end hangs by now: it has started to reply.
async fn quiet_once(run: &mut Run, mut is_done: impl FnMut(&Run, bool) -> bool) {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let (mut ended, mut hangs) = (false, false);
    loop {
        // Asked before the silence, so that this comes after what it looks at.
        let done = is_done(run, hangs);
        match tokio::time::timeout(Duration::from_millis(700), run.bus.recv()).await {
            Ok(event) => {
                let event = event.expect("an event");
                if matches!(event, Event::AgentError { .. } | Event::MessageEnd { .. }) {
                    run.configure(Fault::AcpHangs);
                    ended = true;
                }
                hangs |= ended && matches!(event, Event::TextDelta { .. });
                run.app.handle_event(event).await;
            }
            Err(_) if done => {
                // The pass can start a turn, and then this is not the end.
                poll(run).await;
                if is_done(run, hangs) {
                    return;
                }
                continue;
            }
            Err(_) => assert!(
                tokio::time::Instant::now() < deadline,
                "not done: hangs: {hangs}, Stop: {}, sent {:?}, queued {:?}",
                run.view().cancel_flag.is_some(),
                sent(run),
                queued(run)
            ),
        }
        poll(run).await;
    }
}

/// Whether the turn that runs in `s` is over, also after another one was sent:
/// its task and the session have let go of its flag, and all its events are out.
fn is_over(run: &Run) -> impl Fn() -> bool + use<> {
    let flag = run.view().cancel_flag.as_ref().map(Arc::downgrade);
    move || flag.as_ref().is_none_or(|flag| flag.strong_count() == 0)
}

/// Takes every event of the turn that runs in `s`, up to the end of its task,
/// and hands the app none.
async fn events_of_turn(run: &mut Run) -> Vec<Event> {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let mut events = Vec::new();
    loop {
        let flag = run.view().cancel_flag.as_ref().expect("a turn runs");
        let over = Arc::strong_count(flag) == 1;
        match tokio::time::timeout(Duration::from_millis(100), run.bus.recv()).await {
            Ok(event) => events.push(event.expect("an event")),
            Err(_) if over => return events,
            Err(_) => assert!(tokio::time::Instant::now() < deadline, "the turn ends"),
        }
    }
}

/// Lets housekeeping passes look at the queue until it is `texts`, with no event
/// handled.
async fn poll_until_queued(run: &mut Run, texts: &[&str]) {
    let deadline = tokio::time::Instant::now() + LIMIT;
    while queued(run) != *texts && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        poll(run).await;
    }
    assert_eq!(queued(run), *texts, "a pass has seen the end");
}

/// What the hooks have written to `log`, once there is something and the time
/// for more has passed.
async fn notified(log: &std::path::Path) -> String {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let read = || std::fs::read_to_string(log).unwrap_or_default();
    while read().is_empty() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    read()
}

/// What `s` was sent after the prompt of its first task, in order. The prompt of
/// the next task is shortened to `task`, that of the first one, if it is sent
/// once more, to `again`.
fn sent(run: &Run) -> Vec<String> {
    let messages = run.view().messages.iter();
    messages
        .filter(|m| m.role == Role::User)
        .skip(1)
        .map(|m| m.text_content())
        .map(|text| {
            if text.contains("T-003") {
                "task".to_string()
            } else if text.starts_with("Implement task **T-002**") {
                "again".to_string()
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
        if sent(&run) != ["go on", "again", "task", "first", "second"] || !queued(&run).is_empty() {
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
        if sent(&run) != ["go on", "again", "task", "wake"] {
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
    assert!(
        status.contains(&status_text::autofix_not_delivered("")),
        "{status}"
    );
}

/// `Next` picks the first entry that may go out, and says when there is none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_does_not_send_a_waiting_wake_up() {
    let mut wrong = Vec::new();
    for by_menu in [false, true] {
        let mut run = Box::pin(paused_with_two(Fault::Client)).await;
        next(&mut run, by_menu).await;
        let status = run.app.status.clone();
        if !sent(&run).is_empty() || status != status_text::QUEUE_NEXT_WAITS_FOR_SPEC {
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
        // Until the queue is empty and the last turn has ended.
        let deadline = tokio::time::Instant::now() + LIMIT;
        while !(queued(&run).is_empty() && run.view().cancel_flag.is_none())
            && tokio::time::Instant::now() < deadline
        {
            let wait = Duration::from_millis(500);
            if let Ok(event) = tokio::time::timeout(wait, run.bus.recv()).await {
                run.app.handle_event(event.expect("an event")).await;
            }
            poll(&mut run).await;
        }
        // A skill in a session of its own does not take the paused run up again.
        let rest: &[&str] = if forked {
            &["later", "again", "task", "wake"]
        } else {
            &["again", "task", "wake", "later"]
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
        let says = run.app.status == status_text::QUEUE_NEXT_KEEPS_SPEC_TURN;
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
    let deadline = tokio::time::Instant::now() + LIMIT;
    while !queued(&run).is_empty() && tokio::time::Instant::now() < deadline {
        let wait = Duration::from_millis(500);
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
    let old_is_over = is_over(&run);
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
        run.app.event_bus.publish(error);
    }
    let mut flag = None;
    // Until the old turn is over and the next one hangs.
    let next_hangs = |run: &Run, hangs: bool| {
        if flag.is_none() && !sent(run).is_empty() {
            flag.clone_from(&run.view().cancel_flag);
        }
        hangs && old_is_over()
    };
    Box::pin(quiet_once(&mut run, next_hangs)).await;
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
    if paused != usize::from(!stopped) {
        wrong.push(format!("says {paused} times that it is paused"));
    }
    // The user presses Stop.
    match (&flag, &run.view().cancel_flag) {
        (Some(flag), Some(now)) if Arc::ptr_eq(flag, now) => {
            now.store(true, Ordering::Relaxed);
        }
        (flag, now) => {
            wrong.push(format!("Stop has {now:?} in place of {flag:?}"));
            return wrong;
        }
    }
    drop(flag);
    Box::pin(quiet_once(&mut run, |run, _| {
        run.view().cancel_flag.is_none()
    }))
    .await;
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
        Fault::RemoteFails,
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
        let old = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
        Box::pin(quiet_once(&mut run, |run, _| {
            run.view().last_prompt == "later"
        }))
        .await;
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
    poll_until_queued(&mut run, &["later"]).await;
    Box::pin(quiet_once(&mut run, |_, hangs| hangs)).await;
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
fn turn_with_two_prompts(run: &mut Run) -> Arc<std::sync::atomic::AtomicBool> {
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
    run.app.switch_to_session("other").expect("leave it");
    report(&mut run, "it failed").await;
    end_well(&mut run).await;
    drop(flag);
    assert_eq!(notified(&log).await, "failed\n");
}

/// A session without a run, idle, whose turns have `fault`. Its plan agent has
/// as few steps as its other agents.
async fn idle(fault: Fault) -> Run {
    let mut run = watched(fault).await;
    run.app.session.is_processing = false;
    run.app.session.spec_impl_state = None;
    for agent in &mut run.app.cycleable_agents {
        agent.max_steps = Some(2);
    }
    run
}

/// Hands the app every event until the turn that runs is over and the next one
/// hangs, and nothing comes any more.
async fn then_hang(run: &mut Run) {
    let old_is_over = is_over(run);
    quiet_once(run, |_, hangs| hangs && old_is_over()).await;
}

/// Hands the app every event up to the first that `is_last` accepts, and polls
/// after each.
async fn until(run: &mut Run, is_last: impl Fn(&Event) -> bool) {
    let wait = LIMIT;
    loop {
        let event = tokio::time::timeout(wait, run.bus.recv()).await;
        let event = event.expect("it comes").expect("an event");
        let last = is_last(&event);
        run.app.handle_event(event).await;
        poll(run).await;
        if last {
            return;
        }
    }
}

/// Hands the app every event up to the end of the turn that runs, with `before`
/// done just before that end is handled.
async fn end_after(run: &mut Run, before: impl FnOnce(&mut Run)) {
    let wait = LIMIT;
    loop {
        let event = tokio::time::timeout(wait, run.bus.recv()).await;
        let event = event.expect("it ends").expect("an event");
        if matches!(event, Event::MessageEnd { .. }) {
            before(run);
            run.app.handle_event(event).await;
            return;
        }
        run.app.handle_event(event).await;
    }
}

/// What the user sees in the transcript of `s`.
fn transcript(run: &Run) -> String {
    let messages = run.view().messages.iter();
    messages.map(|m| m.text_content() + "\n").collect()
}

/// The turn of the prompt `turn` has to be the only one, with `waiting` in the
/// queue, and Stop has to end it. Returns what is wrong.
async fn runs_alone(run: &mut Run, turn: &str, waiting: &[&str]) -> Vec<String> {
    let mut wrong = Vec::new();
    if run.view().last_prompt != turn || queued(run) != *waiting {
        let last = &run.view().last_prompt;
        wrong.push(format!("last {last:?}, queued {:?}", queued(run)));
    }
    let Some(flag) = run.view().cancel_flag.clone() else {
        wrong.push("Stop reaches no turn".to_string());
        return wrong;
    };
    flag.store(true, Ordering::Relaxed);
    drop(flag);
    quiet_once(run, |run, _| {
        let view = run.view();
        !view.is_processing && view.cancel_flag.is_none()
    })
    .await;
    let view = run.view();
    if view.is_processing || view.cancel_flag.is_some() {
        wrong.push("a turn runs after Stop".to_string());
    }
    if queued(run) != *waiting {
        wrong.push(format!("after Stop: queued {:?}", queued(run)));
    }
    wrong
}

/// The turn of `/plan`, typed or asked for by the agent, ends once like any
/// other: one queued prompt goes out after it, and Stop reaches that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_turn_ends_once_for_the_queue() {
    let mut wrong = Vec::new();
    for fault in [
        Fault::Client,
        Fault::Remote,
        Fault::Steps,
        Fault::RemoteSteps,
        Fault::Length,
    ] {
        for by_agent in [false, true] {
            let mut run = Box::pin(idle(fault)).await;
            if by_agent {
                run.app.session.is_processing = true;
                run.app.session.pending_plan_task = Some(("think".to_string(), String::new()));
                end_well(&mut run).await;
            } else {
                run.app.execute_slash_command("/plan think").await;
            }
            assert_eq!(run.view().agent_name, "plan");
            until(&mut run, |e| matches!(e, Event::MessageStart { .. })).await;
            queue_prompt(&mut run, "go on");
            queue_prompt(&mut run, "later");
            Box::pin(then_hang(&mut run)).await;
            let found = Box::pin(runs_alone(&mut run, "go on", &["later"])).await;
            let case = format!("{fault:?}, by the agent: {by_agent}");
            wrong.extend(found.iter().map(|w| format!("{case}: {w}")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A plan turn that starts at the end of another one, or from the queue, holds
/// back what is queued behind it, and Stop reaches it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_waits_for_a_plan_turn() {
    let mut wrong = Vec::new();
    for by_agent in [false, true] {
        let mut run = Box::pin(idle(Fault::AcpHangs)).await;
        if by_agent {
            run.app.session.is_processing = true;
            run.app.session.pending_plan_task = Some(("think".to_string(), String::new()));
        } else {
            queue_prompt(&mut run, "/plan think");
        }
        queue_prompt(&mut run, "later");
        run.app.session.last_prompt = "/plan think".to_string();
        if by_agent {
            end_well(&mut run).await;
        } else {
            run.app.advance_input_queue().await;
        }
        let found = Box::pin(runs_alone(&mut run, "/plan think", &["later"])).await;
        wrong.extend(
            found
                .iter()
                .map(|w| format!("by the agent: {by_agent}: {w}")),
        );
        if !run.view().agent_halted {
            wrong.push(format!("by the agent: {by_agent}: not halted"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The task of a run asks for a plan: the next task waits for the plan turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_run_waits_for_the_plan_turn_of_its_task() {
    let mut run = watched(Fault::AcpHangs).await;
    run.app.session.is_processing = true;
    run.app.session.pending_plan_task = Some(("think".to_string(), String::new()));
    end_well(&mut run).await;
    assert_eq!(run.view().agent_name, "plan");
    assert_eq!(run.prompts(), 1, "only the plan turn is sent");
    let rank = run.view().spec_impl_state.as_ref().map(|r| r.current_rank);
    assert_eq!(rank, Some(2), "its end takes the run on");
}

/// A plan turn whose prompt cannot be stored has no start and no end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_goes_on_after_a_plan_turn_that_cannot_be_stored() {
    let mut run = idle(Fault::None).await;
    run.app.storage.delete_session("s").expect("delete it");
    queue_prompt(&mut run, "/plan think");
    queue_prompt(&mut run, "later");
    run.app.advance_input_queue().await;
    assert_eq!(queued(&run), ["later"]);
    until(&mut run, |e| matches!(e, Event::AgentError { .. })).await;
    assert_eq!(run.view().last_prompt, "later");
    assert_eq!(queued(&run), [] as [&str; 0]);
    assert!(transcript(&run).contains("plan failed"), "it is said");
}

/// `/spec add` writes the plan anew in a second turn. It starts when the first
/// one ends, before anything that is queued, and ends once too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_second_turn_of_spec_add_ends_once_for_the_queue() {
    let mut wrong = Vec::new();
    for fault in [
        Fault::Client,
        Fault::Remote,
        Fault::Steps,
        Fault::Length,
        Fault::None,
    ] {
        let mut run = Box::pin(idle(Fault::None)).await;
        let add = "/spec add sample another feature";
        run.app.execute_slash_command(add).await;
        queue_prompt(&mut run, "go on");
        queue_prompt(&mut run, "later");
        // The second turn is sent as the first one ends.
        Box::pin(end_after(&mut run, |run| run.configure(fault))).await;
        if queued(&run) != ["go on", "later"] || run.view().cancel_flag.is_none() {
            wrong.push(format!("{fault:?}: beside it: queued {:?}", queued(&run)));
        }
        Box::pin(then_hang(&mut run)).await;
        let found = Box::pin(runs_alone(&mut run, "go on", &["later"])).await;
        wrong.extend(found.iter().map(|w| format!("{fault:?}: {w}")));
        let stored = run.app.storage.get_messages("s").expect("messages");
        let prompts = stored.iter().filter(|m| m.role == Role::User).count();
        if prompts != 3 {
            wrong.push(format!("{fault:?}: {prompts} turns in place of 3"));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A first turn that was cut off has not added all of it, so the plan is not
/// written anew from that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_off_spec_add_has_no_second_turn() {
    for (fault, turns) in [(Fault::Length, 1), (Fault::Window, 1), (Fault::None, 2)] {
        let mut run = Box::pin(idle(fault)).await;
        let add = "/spec add sample another feature";
        run.app.execute_slash_command(add).await;
        run.settle().await;
        let stored = run.app.storage.get_messages("s").expect("messages");
        let prompts = stored.iter().filter(|m| m.role == Role::User).count();
        assert_eq!(prompts, turns, "{fault:?}");
        let shown = run.view().messages.iter().map(|m| m.text_content());
        let said = shown
            .collect::<String>()
            .contains("was cut off, so the plan");
        assert_eq!(said, turns == 1, "{fault:?}");
    }
}

/// Stop reaches the second turn of `/spec add`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_reaches_the_second_turn_of_spec_add() {
    let mut run = idle(Fault::None).await;
    let add = "/spec add sample another feature";
    run.app.execute_slash_command(add).await;
    queue_prompt(&mut run, "later");
    Box::pin(end_after(&mut run, |run| run.configure(Fault::AcpHangs))).await;
    let wrong = Box::pin(runs_alone(&mut run, add, &["later"])).await;
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(run.view().agent_halted);
}

/// A first turn of `/spec add` that failed has no second one, and leaves none
/// for the end of a later turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_spec_add_sends_no_second_turn() {
    for fault in [Fault::Client, Fault::Remote] {
        let mut run = Box::pin(idle(fault)).await;
        let add = "/spec add sample another feature";
        run.app.execute_slash_command(add).await;
        Box::pin(settle(&mut run)).await;
        run.type_go_on().await;
        Box::pin(settle(&mut run)).await;
        let stored = run.app.storage.get_messages("s").expect("messages");
        let prompts = stored.iter().filter(|m| m.role == Role::User).count();
        assert_eq!(prompts, 2, "{fault:?}: `/spec add` and `go on`");
    }
}

/// The first turn of `/spec add` is over before its error is handled. What it
/// left to do is not for the end of the next turn, and the user is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_add_that_an_error_ends_says_what_is_left() {
    let mut run = idle(Fault::Client).await;
    let add = "/spec add sample another feature";
    run.app.execute_slash_command(add).await;
    queue_prompt(&mut run, "go on");
    let events = events_of_turn(&mut run).await;
    run.configure(Fault::None);
    for event in events {
        run.app.handle_event(event).await;
    }
    Box::pin(settle(&mut run)).await;
    let stored = run.app.storage.get_messages("s").expect("messages");
    let prompts = stored.iter().filter(|m| m.role == Role::User).count();
    assert_eq!(prompts, 2, "`/spec add` and `go on`");
    assert!(transcript(&run).contains("`/spec update sample`"));
}

/// The error of a second turn that cannot be stored names both turns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_turn_of_spec_add_that_cannot_be_stored_is_an_error() {
    let mut run = idle(Fault::None).await;
    let add = "/spec add sample another feature";
    run.app.execute_slash_command(add).await;
    queue_prompt(&mut run, "later");
    let gone = |run: &mut Run| {
        run.app.storage.delete_session("s").expect("delete it");
    };
    Box::pin(end_after(&mut run, gone)).await;
    let wait = LIMIT;
    let mut error = String::new();
    while error.is_empty() {
        let event = tokio::time::timeout(wait, run.bus.recv()).await;
        let event = event.expect("it comes").expect("an event");
        if let Event::AgentError { error: text, .. } = &event {
            error.clone_from(text);
        }
        run.app.handle_event(event).await;
    }
    let old = "spec update generation failed after add: ";
    assert!(error.starts_with(old), "{error}");
    assert_eq!(run.view().last_prompt, "later");
}

/// Makes the hooks of `run` write the kind of each notification to the file
/// that this returns.
fn log_notifications(run: &Run) -> std::path::PathBuf {
    let log = run.app.cwd_path.join("hook.log");
    let mut config = codemason_config::Config::default();
    config.hooks = vec![serde_json::json!({
        "trigger": "on_notification",
        "command": format!("echo $CODEMASON_NOTIFICATION_KIND >> '{}'", log.display()),
    })];
    *run.app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
    log
}

/// A forked skill that cannot be loaded is a failure of its session, also when
/// a housekeeping pass sees the end of its task before the error is handled. It
/// still ends once.
#[tokio::test]
async fn a_forked_skill_that_cannot_start_marks_its_session() {
    let mut wrong = Vec::new();
    for pass_first in [false, true] {
        let mut run = Box::pin(idle(Fault::None)).await;
        add_skill(&run, "forked", true);
        run.app.execute_slash_command("/forked").await;
        queue_prompt(&mut run, "go on");
        queue_prompt(&mut run, "later");
        let packs = run.app.cwd_path.join(".agents");
        std::fs::remove_dir_all(packs).expect("remove it");
        let log = log_notifications(&run);
        run.app.switch_to_session("other").expect("leave it");
        // The task publishes the error. The app has yet to handle it.
        let mut before = Vec::new();
        loop {
            let event = run.bus.recv().await.expect("an event");
            // The notice is what it published before this was an error.
            let failed = match &event {
                Event::AgentError { error, .. } => error.contains("skill failed"),
                Event::AgentNotice { message, .. } => message.contains("skill failed"),
                _ => false,
            };
            before.push(event);
            if failed {
                break;
            }
        }
        if pass_first {
            poll_until_queued(&mut run, &["later"]).await;
        }
        for event in before {
            run.app.handle_event(event).await;
            poll(&mut run).await;
        }
        let view = run.view();
        if !view.errored || view.cancel_flag.is_none() || queued(&run) != ["later"] {
            wrong.push(format!(
                "pass first: {pass_first}: errored: {}, a turn runs: {}, queued {:?}",
                view.errored,
                view.cancel_flag.is_some(),
                queued(&run)
            ));
        }
        let kinds = notified(&log).await;
        if kinds != "failed\n" {
            wrong.push(format!("pass first: {pass_first}: notified {kinds:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A client of the server that `/webapi enable` starts can send a message to an
/// open session. The app has no flag of such a turn. It ends once too: one queued
/// prompt goes out after it, and Stop reaches that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_of_a_web_client_ends_once_for_the_queue() {
    let mut wrong = Vec::new();
    for fault in [
        Fault::Client,
        Fault::Remote,
        Fault::RemoteFails,
        Fault::Steps,
        Fault::RemoteSteps,
        Fault::Refused,
        Fault::Length,
        Fault::None,
    ] {
        for waiting in [&[][..], &["later"][..]] {
            let mut run = Box::pin(idle(fault)).await;
            let processor = run.app.session_processor.clone();
            let mut agent = run.app.session.agent_info.clone();
            agent.model = codemason_agent::agent::ModelRef::split_slash("ollama/scripted");
            agent.max_steps = Some(2);
            let turn = tokio::spawn(async move {
                let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let turn = processor.process_message("s", "from a client", &agent, flag);
                turn.await.is_ok()
            });
            let turn_is_over = move || turn.is_finished();
            until(&mut run, |e| matches!(e, Event::MessageStart { .. })).await;
            queue_prompt(&mut run, "go on");
            for text in waiting {
                queue_prompt(&mut run, text);
            }
            // The app has no flag of the turn that tells when it is over.
            Box::pin(quiet_once(&mut run, |_, hangs| hangs && turn_is_over())).await;
            let found = Box::pin(runs_alone(&mut run, "go on", waiting)).await;
            let case = format!("{fault:?}, waiting: {waiting:?}");
            wrong.extend(found.iter().map(|w| format!("{case}: {w}")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A turn that failed says so before its error: the session then knows that its
/// end is still to come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_says_that_it_failed_before_its_error() {
    for fault in [Fault::Client, Fault::Remote, Fault::RemoteFails, Fault::Acp] {
        let mut run = Box::pin(idle(fault)).await;
        run.dispatch_prompt("go");
        let events = events_of_turn(&mut run).await;
        let at = |is: fn(&Event) -> bool| events.iter().position(is).expect("it came");
        let failed = at(|e| matches!(e, Event::TurnFailed { .. }));
        let error = at(|e| matches!(e, Event::AgentError { .. }));
        assert!(failed < error, "{fault:?}: {events:#?}");
    }
}

/// The end of a failed turn of a web client is late: the next turn could start
/// before it, and that end would be taken for the end of the next one. So the
/// queue goes on at that end, and not at the error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_waits_for_the_end_of_a_failed_turn_without_a_flag() {
    let mut run = watched(Fault::AcpHangs).await;
    run.app.session.spec_impl_state = None;
    drop(turn_with_two_prompts(&mut run));
    run.app.session.cancel_flag = None;
    let failed = Event::TurnFailed {
        session_id: "s".to_string(),
        message_id: "old".to_string(),
    };
    run.app.handle_event(failed).await;
    report(&mut run, "no client").await;
    poll(&mut run).await;
    assert_eq!(queued(&run), ["go on", "later"], "its end is still to come");
    end_well(&mut run).await;
    assert_eq!(queued(&run), ["later"]);
    assert!(
        run.view().cancel_flag.is_some(),
        "Stop reaches the next one"
    );
}

/// Not every error of a turn of a web client says what it is: a turn at its step
/// limit, or one on an older remote server, publishes only the error. The queue
/// waits while that turn works, and goes on once, at its end or when it breaks
/// off without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_waits_while_a_turn_without_a_flag_works() {
    for ends in [true, false] {
        let mut run = watched(Fault::AcpHangs).await;
        run.app.session.spec_impl_state = None;
        drop(turn_with_two_prompts(&mut run));
        run.app.session.cancel_flag = None;
        let working = Working::begin("s");
        report(&mut run, "Reached maximum steps (2)").await;
        poll(&mut run).await;
        assert_eq!(queued(&run), ["go on", "later"], "ends: {ends}: it works");
        if ends {
            end_well(&mut run).await;
        }
        drop(working);
        assert!(ends || run.app.has_pending_work(), "a pass has to look");
        poll(&mut run).await;
        assert_eq!(queued(&run), ["later"], "ends: {ends}");
        assert!(run.view().cancel_flag.is_some(), "ends: {ends}: Stop");
    }
}

/// The app can come to the error of a web client's turn when that is over. The
/// error lets the queue go on then, and the end that follows starts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_end_without_a_flag_starts_nothing_beside_the_next_turn() {
    let mut run = watched(Fault::AcpHangs).await;
    run.app.session.spec_impl_state = None;
    let start = Event::MessageStart {
        session_id: "s".to_string(),
        message_id: "prompt".to_string(),
    };
    run.app.handle_event(start).await;
    drop(turn_with_two_prompts(&mut run));
    run.app.session.cancel_flag = None;
    report(&mut run, "Reached maximum steps (2)").await;
    assert_eq!(queued(&run), ["later"]);
    end_well(&mut run).await;
    poll(&mut run).await;
    assert_eq!(queued(&run), ["later"], "one turn at a time");
    assert!(run.view().cancel_flag.is_some(), "Stop reaches it");
}

/// `Next` is pressed in a turn of a `/spec impl` run, with a flag or of a web
/// client, and an error comes well before its end. The line about the pause is
/// written once, before the next prompt, and not at all after a stop: never beside
/// the next turn, which nothing of the old one ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_end_after_next_writes_no_line_beside_the_next_turn() {
    for has_flag in [true, false] {
        let case = format!("has a flag: {has_flag}");
        let mut run = watched(Fault::AcpHangs).await;
        let working = Working::begin("s");
        let flag = turn_with_two_prompts(&mut run);
        if !has_flag {
            run.app.session.cancel_flag = None;
        }
        run.app.queue_menu_select_next().await;
        report(&mut run, "Reached maximum steps (2)").await;
        poll(&mut run).await;
        // Whatever was sent by now has started when the old end comes.
        if run.view().last_prompt == "go on" {
            run.app
                .handle_event(Event::MessageStart {
                    session_id: "s".to_string(),
                    message_id: "next".to_string(),
                })
                .await;
        }
        let cut_off = Event::TurnCutOff {
            session_id: "s".to_string(),
            message_id: "old".to_string(),
            cause: codemason_agent::event::CutOff::StepLimit,
        };
        run.app.handle_event(cut_off).await;
        end_well(&mut run).await;
        drop((flag, working));
        poll(&mut run).await;
        assert_eq!(run.view().last_prompt, "go on", "{case}");
        assert_eq!(queued(&run), ["later"], "{case}: one turn at a time");
        assert!(run.view().cancel_flag.is_some(), "{case}: Stop reaches it");
        let texts: Vec<String> = run
            .view()
            .messages
            .iter()
            .map(|m| m.text_content())
            .collect();
        let next = texts
            .iter()
            .rposition(|t| t == "go on")
            .expect("it is sent");
        let lines: Vec<usize> = (0..texts.len())
            .filter(|at| texts[*at].contains("Paused at"))
            .collect();
        assert_eq!(lines.len(), usize::from(!has_flag), "{case}: {texts:#?}");
        assert!(lines.iter().all(|at| *at < next), "{case}: {texts:#?}");
    }
}

/// A compaction that fails, and a failed turn whose end never comes, say nothing
/// of the turns after them: the error of the next one ends that, and the queue
/// goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_failure_does_not_hold_the_queue_of_a_later_turn() {
    for (failed, has_end, has_start) in [
        ("compaction", true, true),
        ("compaction", true, false),
        ("lost", false, true),
    ] {
        let case = format!("{failed}, end: {has_end}, start: {has_start}");
        let mut run = idle(Fault::AcpHangs).await;
        let (session_id, message_id) = ("s".to_string(), failed.to_string());
        let event = Event::TurnFailed {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
        };
        run.app.handle_event(event).await;
        report(&mut run, "no client").await;
        if has_end {
            let end = Event::MessageEnd {
                session_id: session_id.clone(),
                message_id,
                reason: codemason_agent::event::FinishReason::Stop,
            };
            run.app.handle_event(end).await;
        }
        drop(turn_with_two_prompts(&mut run));
        run.app.session.cancel_flag = None;
        if has_start {
            let start = Event::MessageStart {
                session_id,
                message_id: "old".to_string(),
            };
            run.app.handle_event(start).await;
        }
        report(&mut run, "HTTP 401").await;
        poll(&mut run).await;
        assert_eq!(queued(&run), ["later"], "{case}");
        assert!(run.view().cancel_flag.is_some(), "{case}: Stop reaches it");
    }
}

/// What is remembered of a turn without a flag ends with the start of the next
/// one: the failed end of that one is its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_failed_end_after_a_start_is_of_the_turn_that_started() {
    let mut run = idle(Fault::AcpHangs).await;
    drop(turn_with_two_prompts(&mut run));
    run.app.session.cancel_flag = None;
    report(&mut run, "no client").await;
    assert_eq!(queued(&run), ["later"]);
    let (session_id, message_id) = ("s".to_string(), "old".to_string());
    let start = Event::MessageStart {
        session_id: session_id.clone(),
        message_id: message_id.clone(),
    };
    run.app.handle_event(start).await;
    let failed = Event::TurnFailed {
        session_id,
        message_id,
    };
    run.app.handle_event(failed).await;
    end_well(&mut run).await;
    assert_eq!(run.view().last_prompt, "later");
    assert_eq!(queued(&run), [] as [&str; 0]);
}

/// The first turn of `/spec add` fails while its task still holds its flag, so
/// its `MessageEnd` ends it. The user is told what is left, but not after a stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_add_that_a_failed_end_ends_says_what_is_left() {
    let mut wrong = Vec::new();
    for fault in [Fault::Client, Fault::Remote] {
        for (held, stopped) in [(true, false), (true, true), (false, true)] {
            let mut run = Box::pin(idle(fault)).await;
            let add = "/spec add sample another feature";
            run.app.execute_slash_command(add).await;
            let events = events_of_turn(&mut run).await;
            let flag = run.view().cancel_flag.clone().expect("a turn runs");
            flag.store(stopped, Ordering::Relaxed);
            let flag = held.then_some(flag);
            for event in events {
                run.app.handle_event(event).await;
            }
            drop(flag);
            Box::pin(settle(&mut run)).await;
            let said = transcript(&run).matches("`/spec update sample`").count();
            if said != usize::from(!stopped) {
                wrong.push(format!(
                    "{fault:?}, held: {held}, stopped: {stopped}: said {said} times"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

//! The keys and the commands of a session in a window of its own: they act on its
//! session, or in the main window when that shows the result.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use codemason_app_core::app::{
    App, ConfiguredProvider, HOUSEKEEPING_INTERVAL, MessageOrigin, PERMISSION_ANSWER_DELAY,
    ProviderSource, QueuedInput, SessionView, add_to_history_for_tests,
};
use codemason_app_core::workflow_editor::Edit;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::permission::ALLOW_ONCE;
use codemason_gui::dialogs::which_key::WHICH_KEY_TITLE;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::panels::prompt::{PROMPT_LABEL, SLASH_LABEL};
use codemason_gui::panels::queue::{QUEUE_MENU_LABEL, delete_entry_label};
use codemason_gui::panels::workflow_editor::STEPS_LABEL;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, ViewportCommand, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, change, draft, open_sessions, press, rig, select, selected, view};

/// What a window sends to call for a person when it does not get the focus.
const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);

/// The sessions `a`, `b` and `c`, the last one selected, with a window for `a`.
fn rig_with_window() -> (Rig, [String; 3], WindowKey) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    let window = rig.tear_off_session(&ids[0]);
    rig.act(|app| {
        app.session.unread = false;
        for index in 0..app.background.len() {
            app.background.view_mut_for_test(index).unread = false;
        }
        app.set_context_panel_shown(false);
        app.show_log = false;
    });
    rig.steps(3);
    rig.windows.commands(ViewportId::ROOT);
    (rig, ids, window)
}

/// Types `command` in `window` and sends it.
fn send(rig: &mut Rig, window: &WindowKey, command: &str) {
    rig.type_in(window, command);
    rig.press_in(window, Modifiers::NONE, Key::Enter);
}

/// [`send`] while the desktop does not draw the main window.
fn send_without_main(rig: &mut Rig, window: &WindowKey, command: &str) {
    let id = viewport_id(window);
    rig.windows.push(id, Event::Text(command.to_string()));
    rig.wait_without_main();
    rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
    rig.wait_without_main();
}

fn queued(text: &str) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    }
}

/// The open session `id`, which is not the selected one.
fn parked<'a>(app: &'a mut App, id: &str) -> &'a mut SessionView {
    let index = app.background.position(id).expect("it is parked");
    app.background.view_mut_for_test(index)
}

/// Lets a prompt of the sessions `ids` start a turn. No provider has the model, so
/// nothing leaves the machine.
fn let_them_send(rig: &mut Rig, ids: [&String; 3]) {
    rig.act(|app| {
        app.configured_provider = Some(ConfiguredProvider {
            id: "test".to_string(),
            name: "test".to_string(),
            source: ProviderSource::Database,
        });
    });
    change(rig, ids, |view, _| {
        view.selected_model = Some("unregistered-test-model".to_string());
    });
}

/// How often `command` was sent to the main window since the last call.
fn count_in_main(rig: &Rig, command: &ViewportCommand) -> usize {
    let commands = rig.windows.commands(ViewportId::ROOT);
    commands.iter().filter(|it| *it == command).count()
}

fn is_in_front(rig: &Rig, pane: PaneId) -> bool {
    rig.state_of(pane) == PanelState::Front
}

/// Whether the prompt of the main window has its keyboard.
fn has_main_prompt_focus(rig: &Rig) -> bool {
    let prompt = rig
        .harness
        .query_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    prompt.is_some_and(|prompt| prompt.is_focused())
}

// ------------------------------------------------------------ its own session

#[test]
fn enter_sends_in_its_own_session() {
    let (mut rig, [a, b, c], window) = rig_with_window();
    let_them_send(&mut rig, [&a, &b, &c]);
    rig.type_text("draft of c");
    send(&mut rig, &window, "for a");
    let has_it = |id: &String| {
        view(&rig, id, |view| {
            let mut messages = view.messages.iter();
            messages.any(|message| message.text_content().contains("for a"))
        })
    };
    assert_eq!([&a, &b, &c].map(has_it), [true, false, false]);
    assert_eq!(draft(&rig, &a), "");
    assert_eq!(draft(&rig, &c), "draft of c");
    assert_eq!(selected(&rig), Some(c));
}

#[test]
fn escape_stops_only_its_own_turn() {
    let (mut rig, [a, _, c], window) = rig_with_window();
    let flags = [&a, &c].map(|_| Arc::new(AtomicBool::new(false)));
    rig.act(|app| {
        for (id, flag) in [&a, &c].into_iter().zip(&flags) {
            app.switch_to_session(id).expect("select");
            app.session.is_processing = true;
            app.session.cancel_flag = Some(Arc::clone(flag));
        }
    });
    rig.steps(3);
    let stopped = || flags.each_ref().map(|flag| flag.load(Ordering::Relaxed));
    rig.press_in(&window, Modifiers::NONE, Key::Escape);
    assert_eq!(stopped(), [true, false]);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert_eq!(stopped(), [true, true]);
}

#[test]
fn the_queue_menu_and_history_work_in_a_window() {
    let (mut rig, [a, _, c], window) = rig_with_window();
    change(&mut rig, [&a, &c], |view, id| {
        view.is_processing = true;
        view.input_queue.push_back(queued(id));
    });
    let id = viewport_id(&window);
    rig.press_in(&window, Modifiers::ALT, Key::Q);
    assert!(rig.windows.has_label(id, QUEUE_MENU_LABEL));
    assert!(rig.harness.query_by_label(QUEUE_MENU_LABEL).is_none());
    // The last row shows the list, in which the entry is marked.
    for _ in 0..3 {
        rig.press_in(&window, Modifiers::NONE, Key::ArrowDown);
    }
    rig.press_in(&window, Modifiers::NONE, Key::Enter);
    rig.press_in(&window, Modifiers::NONE, Key::Delete);
    let count = |id| view(&rig, id, |view| view.input_queue.len());
    assert_eq!((count(&a), count(&c)), (0, 1));
    rig.press_in(&window, Modifiers::NONE, Key::Escape);

    rig.act(|app| add_to_history_for_tests(app, "sent before"));
    rig.press_in(&window, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(draft(&rig, &a), "sent before");
    assert_eq!(draft(&rig, &c), "");
}

#[test]
fn the_slash_menu_opens_in_its_window_only() {
    let (mut rig, [a, _, c], window) = rig_with_window();
    let id = viewport_id(&window);
    rig.type_in(&window, "/verb");
    assert!(rig.windows.has_label(id, SLASH_LABEL));
    assert!(rig.harness.query_by_label(SLASH_LABEL).is_none());
    // Typing in the main window leaves it open.
    rig.type_text("plain");
    assert!(rig.windows.has_label(id, SLASH_LABEL));
    rig.press_in(&window, Modifiers::NONE, Key::Escape);
    assert!(!rig.windows.has_label(id, SLASH_LABEL));
    assert_eq!(draft(&rig, &a), "/verb");
    assert_eq!(draft(&rig, &c), "plain");
}

/// Also while the main window, which styles them all, is not drawn.
#[test]
fn a_theme_command_works_for_all_windows() {
    let (mut rig, [_, b, _], window) = rig_with_window();
    let other = rig.tear_off_session(&b);
    rig.command("/theme dark");
    let fill = |rig: &Rig| rig.harness.ctx.global_style().visuals.panel_fill;
    let before = fill(&rig);
    rig.wait_without_main();
    let frames = rig.windows.frames(viewport_id(&other));
    send_without_main(&mut rig, &window, "/theme light");
    assert_ne!(fill(&rig), before);
    assert!(rig.windows.frames(viewport_id(&other)) > frames);
}

#[test]
fn alt_1_goes_to_the_prompt_of_the_window() {
    let (mut rig, [a, ..], window) = rig_with_window();
    let id = viewport_id(&window);
    rig.press_with(Modifiers::ALT, Key::Num2);
    assert!(is_in_front(&rig, PaneId::Workflow));
    rig.windows.commands(ViewportId::ROOT);
    rig.press_in(&window, Modifiers::NONE, Key::Escape);
    assert!(!rig.windows.is_focused(id, PROMPT_LABEL));
    rig.press_in(&window, Modifiers::ALT, Key::Num1);
    assert!(rig.windows.is_focused(id, PROMPT_LABEL));
    assert!(is_in_front(&rig, PaneId::Workflow));
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 0);
    assert_eq!(draft(&rig, &a), "");
}

#[test]
fn the_leader_keys_are_listed_in_the_window_that_waits() {
    let (mut rig, _, window) = rig_with_window();
    let id = viewport_id(&window);
    rig.windows.push(id, press(CTRL, Key::G));
    rig.steps(4);
    assert!(rig.windows.has_label(id, WHICH_KEY_TITLE));
    assert!(rig.harness.query_by_label(WHICH_KEY_TITLE).is_none());
    // It ends by itself.
    rig.steps(20);
    assert!(!rig.windows.has_label(id, WHICH_KEY_TITLE));
}

#[test]
fn the_session_list_takes_no_keys_of_a_window() {
    let (mut rig, [a, _, c], window) = rig_with_window();
    rig.act(|app| app.sidebar.focused = true);
    rig.steps(3);
    let cursor = rig.app().sidebar.cursor;
    rig.press_in(&window, Modifiers::NONE, Key::ArrowDown);
    rig.press_in(&window, Modifiers::NONE, Key::P);
    assert_eq!(rig.app().sidebar.cursor, cursor);
    assert_eq!(draft(&rig, &a), "p");
    assert_eq!(selected(&rig), Some(c));
}

/// It is read, and stays read, while its window has the keyboard.
#[test]
fn a_session_is_read_while_its_window_has_the_keyboard() {
    let (mut rig, [a, ..], window) = rig_with_window();
    let id = viewport_id(&window);
    let set_unread = |rig: &mut Rig| {
        rig.act(|app| {
            parked(app, &a).unread = true;
        });
        rig.steps(2);
    };
    let is_unread = |rig: &Rig| view(rig, &a, |view| view.unread);
    rig.windows.set_focused(id, false);
    rig.steps(2);
    set_unread(&mut rig);
    assert!(is_unread(&rig), "nobody works in it");
    rig.windows.set_focused(id, true);
    rig.steps(2);
    assert!(!is_unread(&rig));

    // The same without the main window.
    rig.windows.set_focused(id, false);
    rig.steps(2);
    set_unread(&mut rig);
    rig.windows.set_focused(id, true);
    rig.wait_without_main();
    assert!(!is_unread(&rig));
}

// ------------------------------------------------------------- the main window

#[test]
fn session_switch_changes_the_main_window() {
    let (mut rig, [a, b, _], window) = rig_with_window();
    send(&mut rig, &window, &format!("/session switch {b}"));
    assert_eq!(selected(&rig), Some(b));
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    let id = viewport_id(&window);
    assert!(rig.windows.has_label(id, "message of a"));
    assert!(rig.app().has_session_window(&a));

    // One that finds nothing says so in the window, and raises nothing.
    send(&mut rig, &window, "/session switch no-such");
    assert!(rig.windows.has_label_with(id, "no session matches"));
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 0);
}

#[test]
fn alt_l_shows_the_log_of_the_main_window_for_this_session() {
    let (mut rig, [a, ..], window) = rig_with_window();
    assert!(!is_in_front(&rig, PaneId::Log));
    for _ in 0..2 {
        // The second time it is shown already, and is not hidden.
        rig.press_in(&window, Modifiers::ALT, Key::L);
        assert!(rig.app().show_log);
        assert!(is_in_front(&rig, PaneId::Log));
        assert_eq!(selected(&rig).as_ref(), Some(&a));
        assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    }
}

/// The panel is what comes to the front, wherever it is.
#[test]
fn a_panel_with_a_window_is_raised_instead_of_the_main_one() {
    let (mut rig, [a, ..], window) = rig_with_window();
    let (pane, command) = (PaneId::Log, "/log");
    rig.tear_off(pane);
    rig.windows.commands(ViewportId::ROOT);
    rig.windows.commands(viewport_id(pane));
    send(&mut rig, &window, command);
    assert_eq!(rig.times_raised(viewport_id(pane)), 1, "{command}");
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 0, "{command}");
    assert_eq!(selected(&rig).as_ref(), Some(&a));
}

/// The Workflow tab is in the main window, also while a workflow has a window. A
/// queued command only calls for it.
#[test]
fn workflow_view_goes_to_the_main_window_beside_a_workflow_window() {
    for is_queued in [false, true] {
        let (mut rig, [a, ..], window) = rig_with_window();
        rig.open_flow();
        let workflow = viewport_id(rig.tear_off_workflow());
        rig.windows.set_focused(workflow, false);
        rig.windows.set_focused(viewport_id(&window), true);
        rig.steps(5);
        rig.windows.commands(ViewportId::ROOT);
        rig.windows.commands(workflow);
        if is_queued {
            rig.run_in_window(&a, &["/workflow view"]);
            rig.steps(5);
        } else {
            send(&mut rig, &window, "/workflow view");
        }
        let commands = rig.windows.commands(ViewportId::ROOT);
        let count = |wanted| commands.iter().filter(|it| **it == wanted).count();
        let raised = usize::from(!is_queued);
        assert_eq!(count(ViewportCommand::Focus), raised, "{commands:?}");
        if is_queued {
            assert_eq!(count(ATTENTION), 1, "{commands:?}");
        }
        assert!(is_in_front(&rig, PaneId::Workflow));
        let commands = rig.windows.commands(workflow);
        assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
        assert!(!commands.contains(&ATTENTION), "{commands:?}");
        assert_eq!(selected(&rig).as_ref(), Some(&a));
    }
}

#[test]
fn ctrl_down_moves_the_selection_of_the_main_window() {
    let (mut rig, [a, _, c], window) = rig_with_window();
    // What the key does in the main window.
    rig.press_with(CTRL, Key::ArrowDown);
    let next = selected(&rig);
    assert_ne!(next.as_ref(), Some(&c));
    select(&mut rig, &c);
    rig.windows.commands(ViewportId::ROOT);

    rig.press_in(&window, CTRL, Key::ArrowDown);
    assert_eq!(selected(&rig), next);
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    assert!(rig.app().has_session_window(&a));
}

#[test]
fn a_command_runs_while_the_main_window_is_minimized() {
    let (mut rig, [a, ..], window) = rig_with_window();
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    let shown = |rig: &Rig| (rig.app().show_log, rig.app().show_tasks_panel);
    send_without_main(&mut rig, &window, "/log");
    assert_eq!(shown(&rig), (true, false));
    assert_eq!(selected(&rig).as_ref(), Some(&a));
    // A second one runs too, and does not call again.
    send_without_main(&mut rig, &window, "/task");
    assert!(shown(&rig).1);
    rig.wait_without_main();
    let commands = rig.windows.commands(ViewportId::ROOT);
    let count = |wanted| commands.iter().filter(|it| **it == wanted).count();
    assert_eq!(count(ViewportCommand::Focus), 1, "{commands:?}");
    assert_eq!(count(ATTENTION), 1, "{commands:?}");

    // What it shows is there when it is drawn again, and the next one calls.
    rig.steps(3);
    assert!(is_in_front(&rig, PaneId::Tasks));
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    send_without_main(&mut rig, &window, "/log");
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
}

/// It waits for an answer, so it calls although the main window was called before.
#[test]
fn a_dialog_calls_for_a_minimized_main_window_again() {
    let (mut rig, _, window) = rig_with_window();
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    send_without_main(&mut rig, &window, "/log");
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    rig.act(|app| app.show_shortcuts = true);
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
}

/// The transcript, the workflow and the keyboard are asked for without a session,
/// so each request is followed before the next one selects another session.
#[test]
fn what_was_asked_for_last_is_in_front() {
    for is_drawn in [true, false] {
        let (mut rig, [a, b, _], _) = rig_with_window();
        if !is_drawn {
            rig.wait_without_main();
        }
        let switch = format!("/session switch {b}");
        for (commands, session, pane) in [
            ([switch.as_str(), "/workflow view"], &a, PaneId::Workflow),
            (["/workflow view", switch.as_str()], &b, PaneId::Messages),
        ] {
            rig.run_in_window(&a, &commands);
            if !is_drawn {
                rig.wait_without_main();
                assert_eq!(selected(&rig).as_ref(), Some(session), "at once");
            }
            rig.steps(3);
            assert_eq!(selected(&rig).as_ref(), Some(session), "{commands:?}");
            assert!(is_in_front(&rig, pane), "{commands:?}, drawn: {is_drawn}");
            let has_prompt = has_main_prompt_focus(&rig);
            assert_eq!(has_prompt, pane == PaneId::Messages, "{commands:?}");
        }
    }
}

/// The keyboard of the workflow is that of the main window.
#[test]
fn alt_2_leaves_the_keyboard_of_the_window_alone() {
    let (mut rig, [a, ..], window) = rig_with_window();
    rig.press_in(&window, Modifiers::ALT, Key::Num2);
    assert_eq!(selected(&rig).as_ref(), Some(&a));
    assert!(is_in_front(&rig, PaneId::Workflow));
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    assert!(rig.windows.is_focused(viewport_id(&window), PROMPT_LABEL));
    assert!(!has_main_prompt_focus(&rig));
    rig.type_in(&window, "typed");
    assert_eq!(draft(&rig, &a), "typed");
    // Another session is selected: now its prompt has it.
    rig.press_in(&window, CTRL, Key::ArrowDown);
    assert_ne!(selected(&rig).as_ref(), Some(&a));
    assert!(has_main_prompt_focus(&rig));
}

/// Its queue goes on without a key in any window, and while the desktop draws
/// none: eframe still runs the logic of the main one.
#[test]
fn a_queued_command_runs_while_no_window_is_drawn() {
    let (mut rig, [a, b, _], window) = rig_with_window();
    rig.wait_without_main();
    rig.windows.set_focused(viewport_id(&window), false);
    rig.wait_without_main();
    rig.act(|app| {
        let view = parked(app, &a);
        let command = format!("/session switch {b}");
        view.input_queue.push_back(queued(&command));
        view.input_queue.push_back(queued("/about"));
        // As when its turn has ended.
        view.queue_awaits_focus = true;
    });
    let raw = rig.harness.ctx.input(|i| i.raw.clone());
    let mut commands = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while view(&rig, &a, |view| !view.input_queue.is_empty()) {
        assert!(std::time::Instant::now() < deadline, "the queue waits");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let shell = rig.harness.state().shell();
        let run = |ctx: &egui::Context| shell.borrow_mut().logic(ctx);
        let output = rig.harness.ctx.run_logic(&raw, run);
        commands.extend(output.viewport_commands.into_values().flatten());
    }
    assert_eq!(selected(&rig), Some(b));
    // The person works in another program.
    assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
    let asked = commands.iter().filter(|it| **it == ATTENTION).count();
    assert_eq!(asked, 1, "{commands:?}");
}

/// Lets nothing but the queues ask for a pass: no cursor blinks, and nobody looks for
/// pull requests. A pass has just run, so that only a wake can bring the next one.
fn settle(rig: &mut Rig) {
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    rig.app_mut().sidebar.visible = false;
    rig.step_until("nothing runs", |app| !app.has_pending_work());
    while rig.wait_hidden() > 0 {}
    rig.app_mut().jobs_last_poll = Instant::now();
}

/// Lets time pass, for the clock too, without a frame of any window until the session
/// `id` has sent "hello". Nothing but the wakes that the app asks for runs its queue.
#[track_caller]
fn wait_for_hello(rig: &mut Rig, id: &str, what: &str) {
    for _ in 0..20 {
        rig.wait_hidden();
        let is_sent = view(rig, id, |view| {
            let mut messages = view.messages.iter();
            view.input_queue.is_empty() && messages.any(|it| it.text_content() == "hello")
        });
        if is_sent {
            return;
        }
        std::thread::sleep(HOUSEKEEPING_INTERVAL);
    }
    panic!("{what}: the queue waits, and the app asks for no wake");
}

/// The main window runs a command after the pass that has looked at the queue, so
/// something must ask for the next one.
#[test]
fn a_prompt_behind_a_command_for_the_main_window_is_sent() {
    for is_switch in [false, true] {
        let (mut rig, [a, b, c], _) = rig_with_window();
        let_them_send(&mut rig, [&a, &b, &c]);
        settle(&mut rig);
        let command = if is_switch {
            format!("/session switch {b}")
        } else {
            "/log".to_string()
        };
        rig.act(|app| {
            let view = parked(app, &a);
            view.is_processing = true;
            view.input_queue.push_back(queued(&command));
            view.input_queue.push_back(queued("hello"));
        });
        let ends = codemason_agent::event::Event::MessageEnd {
            session_id: a.clone(),
            message_id: "m".to_string(),
            reason: codemason_agent::event::FinishReason::Stop,
        };
        rig.agent.send(ends).expect("the window listens");
        // As the bridge of the events does.
        rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        wait_for_hello(&mut rig, &a, &command);
        // The log is that of the session that asked.
        assert_eq!(selected(&rig), Some(if is_switch { b } else { a }));
        assert_eq!(rig.app().show_log, !is_switch);
    }
}

/// A command of a session that nothing shows waits until something does, which is no
/// matter of a pass either.
#[test]
fn the_queue_of_a_session_goes_on_once_it_is_shown() {
    for gets_window in [false, true] {
        let (mut rig, [a, b, c], _) = rig_with_window();
        let_them_send(&mut rig, [&a, &b, &c]);
        settle(&mut rig);
        rig.act(|app| {
            let view = parked(app, &b);
            view.input_queue.push_back(queued("/verbosity high"));
            view.input_queue.push_back(queued("hello"));
            // As when its turn has ended.
            view.queue_awaits_focus = true;
        });
        rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        rig.wait_hidden();
        assert_eq!(rig.wait_hidden(), 0, "it waits, and asks for nothing");
        rig.app_mut().jobs_last_poll = Instant::now();
        if gets_window {
            rig.tear_off_session(&b);
        } else {
            select(&mut rig, &b);
        }
        wait_for_hello(
            &mut rig,
            &b,
            if gets_window { "window" } else { "selected" },
        );
    }
}

/// What was typed for one session is not sent to the one that is selected then.
#[test]
fn a_held_back_key_does_not_act_on_the_next_session() {
    let (mut rig, [a, b, c], window) = rig_with_window();
    let_them_send(&mut rig, [&a, &c, &b]);
    rig.type_text("draft of b");
    select(&mut rig, &c);
    // Enter waits for the frame after the one in which the text is typed.
    let events = &mut rig.harness.input_mut().events;
    events.push(Event::Text("/verbosity high".to_string()));
    events.push(press(Modifiers::NONE, Key::Enter));
    let before = view(&rig, &b, |view| view.messages.len());
    let id = viewport_id(&window);
    rig.windows
        .push(id, Event::Text(format!("/session switch {b}")));
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
    rig.steps(3);
    assert_eq!(selected(&rig).as_ref(), Some(&b));
    assert_eq!(draft(&rig, &b), "draft of b");
    assert_eq!(view(&rig, &b, |view| view.messages.len()), before);
    assert_eq!(draft(&rig, &c), "/verbosity high");
}

/// The same for what comes in the frame in which a queued command selects it, as
/// the logic of a frame runs before its keys are read.
#[test]
fn what_is_typed_in_the_frame_of_a_queued_switch_does_not_act_on_the_next_session() {
    let mut wrong = Vec::new();
    for event in [
        press(Modifiers::NONE, Key::Enter),
        Event::Text("typed".to_string()),
        Event::Paste("pasted".to_string()),
        Event::Ime(ImeEvent::Commit("composed".to_string())),
    ] {
        let (mut rig, [a, b, c], _) = rig_with_window();
        let_them_send(&mut rig, [&a, &c, &b]);
        rig.type_text("draft of b");
        select(&mut rig, &c);
        assert!(has_main_prompt_focus(&rig));
        let before = view(&rig, &b, |view| view.messages.len());

        rig.run_in_window(&a, &[&format!("/session switch {b}")]);
        rig.harness.input_mut().events.push(event.clone());
        rig.steps(3);
        assert_eq!(selected(&rig).as_ref(), Some(&b));
        let sent = view(&rig, &b, |view| view.messages.len()) - before;
        // What comes later is for the session that is shown.
        let changed = draft(&rig, &b);
        rig.type_text("!");
        if (changed.as_str(), sent) != ("draft of b", 0) || draft(&rig, &b) != "draft of b!" {
            wrong.push((event, changed, sent));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Nobody has seen the question yet.
#[test]
fn a_key_in_the_frame_of_a_queued_command_does_not_answer_its_dialog() {
    let (mut rig, [a, ..], _) = rig_with_window();
    rig.run_in_window(&a, &[&format!("/session delete {a}")]);
    let events = &mut rig.harness.input_mut().events;
    events.push(press(Modifiers::NONE, Key::Enter));
    rig.steps(3);
    assert!(rig.app().row_action_confirm_open());
}

/// Where the control `label` of the main window is.
fn place(rig: &Rig, label: &str) -> Pos2 {
    rig.harness.get_by_label(label).rect().center()
}

/// The press or the release of the primary button.
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Draws a frame of the main window with `events`.
fn frame_with(rig: &mut Rig, events: &[Event]) {
    rig.harness.input_mut().events.extend_from_slice(events);
    rig.steps(1);
}

/// Clicks on `label` around the frame in which a queue selects `b` instead of `c`.
/// `prepare` gives both sessions `wanted` requests or queued prompts, and the control.
fn click_around_a_switch(prepare: impl Fn(&mut Rig, [&String; 2]), label: &str, wanted: usize) {
    let mut wrong = Vec::new();
    // What the button does in the frame before, in that of the switch and after it.
    for (name, before, during, after) in [
        ("a click", &[][..], &[true, false][..], &[][..]),
        ("a release", &[true], &[false], &[]),
        ("a press", &[], &[true], &[false]),
        ("a held button", &[true], &[], &[false]),
    ] {
        let (mut rig, [a, b, c], _) = rig_with_window();
        prepare(&mut rig, [&b, &c]);
        let at = place(&rig, label);
        let events = |steps: &[bool]| -> Vec<Event> {
            steps.iter().map(|pressed| button(at, *pressed)).collect()
        };
        frame_with(&mut rig, &[Event::PointerMoved(at)]);
        frame_with(&mut rig, &events(before));
        rig.run_in_window(&a, &[&format!("/session switch {b}")]);
        frame_with(&mut rig, &events(during));
        assert_eq!(selected(&rig).as_ref(), Some(&b), "{name}");
        assert_eq!(place(&rig, label), at, "{name}: it is in the same place");
        frame_with(&mut rig, &events(after));
        rig.steps(2);
        let left = |rig: &Rig| {
            [&b, &c].map(|id| {
                view(rig, id, |view| {
                    view.permission_queue.len() + view.input_queue.len()
                })
            })
        };
        let kept = left(&rig);
        // Later clicks count.
        frame_with(&mut rig, &events(&[true]));
        frame_with(&mut rig, &events(&[false]));
        rig.steps(2);
        let clicked = left(&rig);
        if kept != [wanted; 2] || clicked != [wanted - 1, wanted] {
            wrong.push((name, kept, clicked));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Gives each of the sessions `ids` a permission request that can be answered, and
/// selects the last one.
fn ask_in(rig: &mut Rig, ids: [&String; 2]) {
    rig.act(|app| {
        for id in ids {
            app.switch_to_session(id).expect("select");
            let request = PermissionRequest {
                id: format!("request of {id}"),
                session_id: id.clone(),
                permission: "bash".to_string(),
                patterns: vec!["ls".to_string()],
                metadata: serde_json::Value::Null,
                tool_call_id: None,
            };
            app.session.permission_queue.push_back(request);
            // As when it arrives: the delay of its answer starts.
            app.note_permission_front();
        }
    });
    rig.steps(5);
    rig.app_mut()
        .advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
    rig.steps(2);
}

/// The buttons of the question are in the same place for every session.
#[test]
fn a_click_in_the_frame_of_a_queued_switch_does_not_answer_the_next_session() {
    click_around_a_switch(ask_in, ALLOW_ONCE, 1);
}

/// Assistive technology names the control and not the session.
#[test]
fn an_accessible_click_in_the_frame_of_a_queued_switch_does_not_answer_the_next_session() {
    let (mut rig, [a, b, c], _) = rig_with_window();
    ask_in(&mut rig, [&b, &c]);
    rig.run_in_window(&a, &[&format!("/session switch {b}")]);
    rig.harness.get_by_label(ALLOW_ONCE).click_accesskit();
    rig.steps(3);
    assert_eq!(selected(&rig).as_ref(), Some(&b));
    let left = [&b, &c].map(|id| view(&rig, id, |view| view.permission_queue.len()));
    assert_eq!(left, [1, 1]);
    rig.harness.get_by_label(ALLOW_ONCE).click_accesskit();
    rig.steps(3);
    assert_eq!(view(&rig, &b, |view| view.permission_queue.len()), 0);
}

/// Text that is being selected with the pointer in one session.
#[test]
fn a_drag_ends_with_a_queued_switch() {
    for is_released in [true, false] {
        let (mut rig, [a, b, _], _) = rig_with_window();
        let rect = rig.harness.get_by_label("message of c").rect();
        let start = rect.left_center() + egui::vec2(2.0, 0.0);
        let end = start + egui::vec2(40.0, 0.0);
        frame_with(&mut rig, &[Event::PointerMoved(start)]);
        frame_with(&mut rig, &[button(start, true)]);
        frame_with(&mut rig, &[Event::PointerMoved(end)]);
        let dragged = rig.harness.ctx.dragged_id();
        assert!(dragged.is_some());

        rig.run_in_window(&a, &[&format!("/session switch {b}")]);
        let release = [button(end, false)];
        frame_with(&mut rig, if is_released { &release } else { &[] });
        assert_eq!(selected(&rig).as_ref(), Some(&b));
        // No widget hears that it is dragged or let go.
        let ctx = &rig.harness.ctx;
        assert_eq!(ctx.dragged_id(), None, "released: {is_released}");
        assert_ne!(ctx.drag_stopped_id(), dragged, "released: {is_released}");

        // Nor does egui go on with the selection.
        frame_with(&mut rig, &[Event::PointerMoved(Pos2::new(700.0, 300.0))]);
        let cursor = rig.harness.output().platform_output.cursor_icon;
        assert_eq!(cursor, egui::CursorIcon::Default, "released: {is_released}");
    }
}

/// The same for a control that is no dialog.
#[test]
fn a_click_in_the_frame_of_a_queued_switch_deletes_nothing_of_the_next_session() {
    let queue = |rig: &mut Rig, ids: [&String; 2]| {
        change(rig, ids, |view, _| {
            view.input_queue.push_back(queued("first"));
            view.input_queue.push_back(queued("second"));
            // The queue waits for the end of the turn.
            view.is_processing = true;
        });
    };
    click_around_a_switch(queue, &delete_entry_label(0), 2);
}

/// A new worktree takes some seconds, and its session selects itself.
#[test]
fn what_is_typed_in_the_frame_of_a_new_branch_session_does_not_go_into_it() {
    let mut rig = rig();
    let folder = rig.app().cwd_path.clone();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .current_dir(&folder)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let [c] = open_sessions(&mut rig, ["c"]);
    rig.act(|app| {
        support::allow_session_root(app, &folder);
        app.worktree_root = Some(folder.join("trees"));
    });
    // The worktree is made on the one blocking thread of this runtime, which waits until
    // the gate is dropped. It could be ready before anything was typed otherwise.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let (gate, opened) = std::sync::mpsc::channel::<()>();
    let mut gate = Some(gate);
    drop(runtime.spawn_blocking(move || opened.recv().is_err()));
    rig.act(|app| {
        runtime.block_on(app.execute_slash_command("/session new --branch topic"));
    });
    rig.steps(5);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut frames = 0;
    while selected(&rig).as_ref() == Some(&c) {
        assert!(std::time::Instant::now() < deadline, "{}", rig.app().status);
        std::thread::sleep(std::time::Duration::from_millis(5));
        frame_with(&mut rig, &[Event::Text("x".to_string())]);
        frames += 1;
        drop(gate.take());
    }
    rig.steps(3);
    assert_eq!(rig.app().session.input, "");
    // What comes later does.
    rig.type_text("y");
    assert_eq!(rig.app().session.input, "y");
    assert_eq!(draft(&rig, &c), "x".repeat(frames - 1));
}

/// The workflow in a window of its own has nothing to do with the switch.
#[test]
fn a_queued_switch_leaves_the_waiting_keys_of_another_window_alone() {
    let (mut rig, [a, b, _], _) = rig_with_window();
    rig.open_flow();
    let workflow = rig.tear_off_workflow();
    let id = viewport_id(&workflow);
    let description = |rig: &Rig| {
        rig.read_in(&workflow, |document| {
            document.workflow().description.clone()
        })
    };
    let start = description(&rig);
    rig.in_workflow(&workflow, |app| {
        let edit = Edit::SetDescription("changed".to_string());
        assert!(app.change_workflow(|document| document.edit(&edit, None)));
    });
    rig.steps(3);
    assert!(rig.windows.is_focused(id, STEPS_LABEL));
    // The key waits for the frame after the text.
    rig.windows.push(id, Event::Text("x".to_string()));
    rig.windows.push(id, press(CTRL, Key::Z));
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    assert_eq!(description(&rig), "changed");
    rig.run_in_window(&a, &[&format!("/session switch {b}")]);
    rig.steps(3);
    assert_eq!(selected(&rig), Some(b));
    assert_eq!(description(&rig), start);
}

/// A word that is being composed stays out of both sessions.
#[test]
fn a_composed_word_is_not_split_over_two_sessions() {
    for is_queued in [true, false] {
        let (mut rig, [a, b, c], window) = rig_with_window();
        rig.type_text("x");
        rig.harness.event(Event::Ime(ImeEvent::Preedit {
            text: "ka".to_string(),
            active_range_chars: None,
        }));
        rig.steps(2);
        assert_eq!(draft(&rig, &c), "xka");

        let command = format!("/session switch {b}");
        if is_queued {
            rig.run_in_window(&a, &[&command]);
        } else {
            let id = viewport_id(&window);
            rig.windows.push(id, Event::Text(command));
            rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
            rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
            rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        }
        rig.harness.step();
        assert_eq!(selected(&rig).as_ref(), Some(&b), "queued: {is_queued}");
        assert_eq!(draft(&rig, &c), "x", "queued: {is_queued}");
        // The input method is told, so that it does not go on with the word.
        let ime = rig.harness.output().platform_output.ime.as_ref();
        assert!(ime.is_some_and(|ime| ime.should_interrupt_composition));
        rig.steps(2);
        assert_eq!(draft(&rig, &b), "", "queued: {is_queued}");
    }
}

// ------------------------------------------------------------ later than asked

/// The person goes on typing where they are. [`session_switch_changes_the_main_window`]
/// is the other case: what they ask for just now is raised.
#[test]
fn a_queued_command_asks_for_attention_and_takes_no_focus() {
    // A command, and the panel with a window of its own that shows the result.
    for (command, pane) in [
        ("/session switch", None),
        ("/log", None),
        ("/log", Some(PaneId::Log)),
        ("/workflow view", None),
        ("/session delete", None),
    ] {
        let (mut rig, [a, b, _], window) = rig_with_window();
        if let Some(pane) = pane {
            rig.tear_off(pane);
            rig.windows.set_focused(viewport_id(pane), false);
        }
        let id = viewport_id(&window);
        rig.windows.set_focused(id, true);
        rig.steps(5);
        let shown_in = pane.map_or(ViewportId::ROOT, viewport_id);
        for window in [ViewportId::ROOT, shown_in, id] {
            rig.windows.commands(window);
        }
        let line = match command {
            "/session switch" => format!("{command} {b}"),
            "/session delete" => format!("{command} {a}"),
            _ => command.to_string(),
        };
        rig.run_in_window(&a, &[&line]);
        rig.steps(5);
        for window in [ViewportId::ROOT, shown_in] {
            let commands = rig.windows.commands(window);
            let what = format!("{line}, {pane:?}: {commands:?}");
            assert!(!commands.contains(&ViewportCommand::Focus), "{what}");
            let asked = commands.iter().filter(|it| **it == ATTENTION).count();
            assert_eq!(asked, usize::from(window == shown_in), "{what}");
            if window == shown_in {
                // Without a pane it is the main one, which is read already.
                break;
            }
        }
    }
}

#[test]
fn a_queued_command_does_not_call_for_a_main_window_with_the_focus() {
    let (mut rig, [a, b, _], window) = rig_with_window();
    rig.windows.set_focused(viewport_id(&window), false);
    let root = rig.harness.input_mut().viewports.get_mut(&ViewportId::ROOT);
    root.expect("the main window").focused = Some(true);
    rig.steps(2);
    rig.windows.commands(ViewportId::ROOT);
    rig.run_in_window(&a, &[&format!("/session switch {b}")]);
    rig.steps(5);
    assert_eq!(selected(&rig), Some(b));
    let commands = rig.windows.commands(ViewportId::ROOT);
    assert!(!commands.contains(&ATTENTION), "{commands:?}");
    assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
}

/// Two queued commands call for a minimized main window once. What the person
/// asks for after that still raises it.
#[test]
fn a_command_raises_the_main_window_that_a_queued_one_only_called_for() {
    let (mut rig, [a, ..], window) = rig_with_window();
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    for command in ["/log", "/task"] {
        rig.run_in_window(&a, &[command]);
        rig.wait_without_main();
    }
    let commands = rig.windows.commands(ViewportId::ROOT);
    let asked = commands.iter().filter(|it| **it == ATTENTION).count();
    assert_eq!(asked, 1, "{commands:?}");
    assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
    send_without_main(&mut rig, &window, "/log");
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
}

#[test]
fn a_command_does_not_call_again_after_a_dialog() {
    let (mut rig, _, window) = rig_with_window();
    rig.wait_without_main();
    rig.windows.commands(ViewportId::ROOT);
    for is_open in [true, false] {
        rig.act(|app| app.show_shortcuts = is_open);
        rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        rig.wait_without_main();
    }
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 1);
    send_without_main(&mut rig, &window, "/log");
    assert!(rig.app().show_log);
    assert_eq!(count_in_main(&rig, &ViewportCommand::Focus), 0);
}

//! A session in a window of its own, beside the main window, which shows
//! another session or a note where that one was.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_agent::message::Message;
use codemason_app_core::app::{
    App, ConfiguredProvider, MessageOrigin, PendingQuestion, ProviderSource, QuestionRequest,
    QueuedInput, RowAction, SessionView,
};
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::about;
use codemason_gui::dialogs::context_menu::CONTEXT_MENU_LABEL;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{
    BRING_BACK, OWN_WINDOW_NOTE, SHOW_WINDOW, WindowKey, viewport_id,
};
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::question_widget::{ANSWER_LABEL, held_state_for_test};
use codemason_gui::panels::status_bar::session_status_ui;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, ViewportCommand, pos2, vec2};

use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, rig};

/// Opens a session for each of `names`, each with one message `message of <name>`,
/// and selects the last one.
fn open_sessions<const N: usize>(rig: &mut Rig, names: [&str; N]) -> [String; N] {
    let folder = rig.app().cwd_path.clone();
    let ids = names.map(|name| {
        let mut id = String::new();
        rig.act(|app| {
            app.open_new_session_in(folder.clone()).expect("session");
            id = app.session.session_id.clone().expect("id");
            let text = format!("message of {name}");
            app.session.messages = vec![Message::user_text(&id, text)];
        });
        id
    });
    rig.steps(5);
    ids
}

/// Selects the session `id`.
fn select(rig: &mut Rig, id: &str) {
    rig.act(|app| app.switch_to_session(id).expect("select"));
    rig.steps(5);
}

/// Changes the open sessions `ids`, and selects the last one.
fn change<const N: usize>(
    rig: &mut Rig,
    ids: [&String; N],
    change: impl Fn(&mut SessionView, &str),
) {
    rig.act(|app| {
        for id in ids {
            app.switch_to_session(id).expect("select");
            change(&mut app.session, id);
        }
    });
    rig.steps(5);
}

/// Asks the selected session `id` for a password.
fn ask_password(app: &mut App, id: &str) {
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "password".to_string(),
            session_id: id.to_string(),
            question: "The password?".to_string(),
            options: Vec::new(),
            default_index: None,
            expire_at_ms: None,
            secret: true,
        }));
}

/// The open session `id`, selected or not.
fn view<R>(rig: &Rig, id: &str, read: impl FnOnce(&SessionView) -> R) -> R {
    let app = rig.app();
    let mut views = std::iter::once(&app.session).chain(app.background.iter());
    read(
        views
            .find(|view| view.session_id.as_deref() == Some(id))
            .expect("the session is open"),
    )
}

/// What is typed and not sent in the session `id`.
fn draft(rig: &Rig, id: &str) -> String {
    view(rig, id, |view| view.input.clone())
}

/// The session that the main window works on.
fn selected(rig: &Rig) -> Option<String> {
    rig.app().session.session_id.clone()
}

/// The ids of the windows, without the main one.
fn open_windows(rig: &Rig) -> usize {
    rig.windows.open().len()
}

/// Whether the main window shows `text`.
fn main_shows(rig: &Rig, text: &str) -> bool {
    rig.harness.query_by_label(text).is_some()
}

/// A window for the selected session, with another one behind it.
fn rig_with_window() -> (Rig, String, WindowKey) {
    let mut rig = rig();
    let [_, id] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&id);
    assert_eq!(open_windows(&rig), 1);
    (rig, id, window)
}

#[test]
fn three_sessions_in_three_windows() {
    let mut rig = rig();
    let names = ["a", "b", "c", "d"];
    let ids = open_sessions(&mut rig, names);
    let windows: Vec<_> = ids[..3].iter().map(|id| rig.tear_off_session(id)).collect();
    assert_eq!(open_windows(&rig), 3);
    for (window, own) in windows.iter().zip(names) {
        for name in names {
            let message = format!("message of {name}");
            let is_shown = rig.windows.has_label(viewport_id(window), &message);
            assert_eq!(is_shown, name == own, "{name} in the window of {own}");
        }
    }
    for name in names {
        let message = format!("message of {name}");
        assert_eq!(main_shows(&rig, &message), name == "d", "{name}");
    }
    assert!(!main_shows(&rig, OWN_WINDOW_NOTE));
    assert_eq!(selected(&rig).as_deref(), Some(ids[3].as_str()));

    // What is typed in a window goes to its session.
    for (window, name) in windows.iter().zip(names) {
        rig.type_in(window, &format!("draft of {name}"));
    }
    for (id, name) in ids[..3].iter().zip(names) {
        assert_eq!(draft(&rig, id), format!("draft of {name}"));
    }
    assert_eq!(draft(&rig, &ids[3]), "");
}

#[test]
fn a_prompt_is_sent_to_the_session_of_its_window() {
    let mut rig = rig();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    change(&mut rig, [&a, &b], |view, _| {
        view.is_processing = true;
        view.selected_model = Some("ollama/qwen2.5".to_string());
    });
    rig.act(|app| {
        // Only for the check that there is one: the turns seem to run, so what is
        // sent waits in the queue.
        app.configured_provider = Some(ConfiguredProvider {
            id: "ollama".to_string(),
            name: "Ollama".to_string(),
            source: ProviderSource::Database,
        });
    });
    let window = rig.tear_off_session(&a);
    rig.type_in(&window, "for a");
    rig.press_in(&window, Modifiers::NONE, Key::Enter);
    let queue = |id| view(&rig, id, |view| view.input_queue.len());
    assert_eq!((queue(&a), queue(&b)), (1, 0));
    assert_eq!(draft(&rig, &a), "");
    let shown = |window| rig.windows.has_label_with(viewport_id(window), "1 queued");
    assert!(shown(&window));
}

#[test]
fn a_window_shows_the_state_the_model_and_the_folder() {
    let (mut rig, id, window) = rig_with_window();
    let folder = rig.app().cwd.clone();
    let shows = |rig: &Rig, text: &str| rig.windows.has_label(viewport_id(&window), text);
    assert!(shows(&rig, &folder), "{folder}");
    assert!(shows(&rig, "Ready"));

    // What a command says is said in the window of its session.
    rig.act(|app| {
        let entered = app.enter_session(&id).expect("it has a window");
        app.status = "running: bash".to_string();
        app.session.is_processing = true;
        app.session.prompt_start_time = Instant::now().checked_sub(Duration::from_secs(65));
        app.leave_session(entered);
    });
    rig.steps(3);
    assert!(shows(&rig, "running: bash") && !main_shows(&rig, "running: bash"));
    assert!(rig.windows.has_label_with(viewport_id(&window), "1:0"));
}

#[test]
fn a_long_folder_and_model_leave_room_for_the_state() {
    let mut app = support::make_app();
    app.status = "running: bash".to_string();
    app.cwd = format!("~/{}", "folder/".repeat(40));
    let model = format!("provider/{}", "model-".repeat(40));
    app.update_cached_provider_model_label(Some(model.clone()));
    let palette = codemason_gui::palette::palette_for(&app, &egui::Context::default());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(vec2(420.0, 40.0))
        .build_ui(|ui| session_status_ui(ui, &app, &palette));
    harness.run();
    let rect = |label: &str| harness.get_by_label(label).rect();
    let (state, model, folder) = (rect(&app.status), rect(&model), rect(&app.cwd));
    assert!(state.right() <= model.left(), "{state} {model}");
    assert!(model.right() <= folder.left(), "{model} {folder}");
    assert!(state.width() > 60.0 && model.width() > 60.0 && folder.width() > 60.0);
    assert!(folder.right() <= 420.0);
}

#[test]
fn the_main_window_shows_the_note() {
    let (rig, id, window) = rig_with_window();
    assert_eq!(selected(&rig), Some(id));
    assert!(rig.windows.has_label(viewport_id(&window), "message of b"));
    assert!(rig.windows.has_label(viewport_id(&window), PROMPT_LABEL));
    for text in [OWN_WINDOW_NOTE, SHOW_WINDOW, BRING_BACK] {
        assert!(main_shows(&rig, text), "{text}");
    }
    for text in ["message of b", PROMPT_LABEL] {
        assert!(!main_shows(&rig, text), "{text}");
    }
    assert!(rig.is_docked(PaneId::Prompt), "its pane stays");
    let title = rig.windows.title(viewport_id(&window));
    assert_eq!(
        title,
        rig.app().session_window_title(&selected(&rig).expect("id"))
    );
}

#[test]
fn show_window_raises_it() {
    let (mut rig, _, window) = rig_with_window();
    rig.windows.commands(viewport_id(&window));
    rig.harness.get_by_label(SHOW_WINDOW).click();
    rig.steps(3);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    assert!(main_shows(&rig, OWN_WINDOW_NOTE));
}

/// The App alone can say that a session has a window.
#[test]
fn show_window_opens_one_that_the_shell_does_not_have() {
    let mut rig = rig();
    let [_, id] = open_sessions(&mut rig, ["a", "b"]);
    rig.act(|app| app.open_session_window(&id).expect("open"));
    rig.steps(3);
    assert_eq!(open_windows(&rig), 0);
    rig.harness.get_by_label(SHOW_WINDOW).click();
    rig.steps(5);
    assert_eq!(open_windows(&rig), 1);
    let window = viewport_id(WindowKey::Session(id));
    assert!(rig.windows.has_label(window, "message of b"));
}

#[test]
fn bring_it_back_closes_it() {
    let (mut rig, id, _) = rig_with_window();
    rig.harness.get_by_label(BRING_BACK).click();
    rig.steps(5);
    assert_eq!(open_windows(&rig), 0);
    assert!(!rig.app().has_session_window(&id));
    assert!(main_shows(&rig, "message of b") && main_shows(&rig, PROMPT_LABEL));
    assert!(!main_shows(&rig, OWN_WINDOW_NOTE));
}

#[test]
fn asking_again_raises_the_window() {
    let (mut rig, id, window) = rig_with_window();
    rig.windows.commands(viewport_id(&window));
    rig.tear_off_session(&id);
    assert_eq!(open_windows(&rig), 1);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
}

#[test]
fn bring_all_tabs_back_includes_the_sessions() {
    let (mut rig, id, _) = rig_with_window();
    rig.tear_off(PaneId::Log);
    assert_eq!(open_windows(&rig), 2);
    rig.run("window.bring_back");
    assert_eq!(open_windows(&rig), 0);
    assert!(rig.is_docked(PaneId::Log) && !rig.app().has_session_window(&id));
}

#[test]
fn typing_beside_the_note_goes_nowhere() {
    let (mut rig, id, window) = rig_with_window();
    rig.type_in(&window, "the draft");
    let before = view(&rig, &id, |view| view.messages.len());
    let state = |rig: &Rig| {
        view(rig, &id, |view| {
            let sent = view.messages.len() + view.input_queue.len();
            let attached = view.pending_attachments.len();
            (view.input.clone(), view.input_cursor, sent, attached)
        })
    };
    let expected = ("the draft".to_string(), 9, before, 0);
    assert_eq!(state(&rig), expected);

    rig.type_text("nowhere");
    assert_eq!(state(&rig), expected, "typed");
    rig.harness.event(Event::Paste("nowhere".to_string()));
    rig.steps(3);
    assert_eq!(state(&rig), expected, "pasted");
    let picture = egui::ColorImage::filled([1, 1], egui::Color32::RED);
    rig.harness.event(Event::PasteImage(Arc::new(picture)));
    rig.steps(3);
    assert_eq!(state(&rig), expected, "a picture");
    for key in [Key::Backspace, Key::Delete, Key::ArrowUp, Key::Enter] {
        rig.press_with(Modifiers::NONE, key);
        assert_eq!(state(&rig), expected, "{key:?}");
    }

    // Tab goes to the buttons of the note. In the prompt it changes the agent.
    let agent = |rig: &Rig| view(rig, &id, |view| view.agent_name.clone());
    let before = agent(&rig);
    rig.press_with(Modifiers::NONE, Key::Tab);
    assert_eq!(agent(&rig), before, "Tab");

    // A compaction locks the prompt without a dialog that would take the keys.
    rig.act(|app| app.session.compact_in_progress = true);
    rig.type_text("nowhere");
    assert_eq!(state(&rig), expected, "typed during a compaction");
    let plain = [Key::Backspace, Key::Delete, Key::ArrowUp, Key::Enter];
    let plain = plain.map(|key| (Modifiers::NONE, key));
    let with_ctrl = [Key::U, Key::W, Key::K].map(|key| (CTRL, key));
    for (modifiers, key) in plain.into_iter().chain(with_ctrl) {
        rig.press_with(modifiers, key);
        assert_eq!(state(&rig), expected, "{key:?} during a compaction");
    }
    // A dialog in front still gets its keys. The question cannot be asked about a
    // session that is busy, but the session can become busy while it is open.
    rig.act(|app| {
        app.session.compact_in_progress = false;
        app.request_delete_session(&id).expect("ask");
        app.session.compact_in_progress = true;
    });
    rig.steps(3);
    assert!(rig.app().row_action_confirm.is_some());
    // "No" is selected.
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert!(rig.app().row_action_confirm.is_none());
    assert_eq!(state(&rig), expected);
    rig.act(|app| app.session.compact_in_progress = false);
    rig.steps(3);

    // The menu of the queue belongs to the prompt too, and would take all keys.
    rig.press_with(Modifiers::ALT, Key::Q);
    assert!(!rig.app().queue_menu_open);
    // The other shortcuts still act.
    rig.press_with(CTRL, Key::P);
    assert!(rig.app().palette.is_some());
}

#[test]
fn closing_keeps_everything() {
    let mut rig = rig();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&a);
    rig.type_in(&window, "the draft");
    rig.press_in(&window, Modifiers::NONE, Key::ArrowLeft);
    rig.press_in(&window, Modifiers::NONE, Key::ArrowLeft);
    let picture = rig.dir.path().join("picture.png");
    rig.act(|app| {
        let entered = app.enter_session(&a).expect("it has a window");
        app.session.pending_attachments.push(picture.clone());
        app.session.input_queue.push_back(QueuedInput {
            text: "queued".to_string(),
            image_paths: Vec::new(),
            origin: MessageOrigin::User,
        });
        app.leave_session(entered);
    });
    rig.close_window(&window);
    assert_eq!(open_windows(&rig), 0);
    assert_eq!(selected(&rig), Some(b), "closing selects nothing");

    select(&mut rig, &a);
    let app = rig.app();
    let session = &app.session;
    assert_eq!(
        (session.input.as_str(), session.input_cursor),
        ("the draft", 7)
    );
    assert_eq!(session.pending_attachments, [picture]);
    assert_eq!(session.input_queue.len(), 1);
    drop(app);
    let prompt = rig.harness.get_by_label(PROMPT_LABEL);
    assert_eq!(prompt.value().as_deref(), Some("the draft"));
}

#[test]
fn a_deleted_session_closes_its_window() {
    for is_selected in [false, true] {
        let mut rig = rig();
        let [a, b] = open_sessions(&mut rig, ["a", "b"]);
        let id = if is_selected { b } else { a };
        rig.tear_off_session(&id);
        assert_eq!(open_windows(&rig), 1);
        rig.act(|app| app.request_delete_session(&id).expect("ask"));
        rig.steps(5);
        rig.press_with(Modifiers::NONE, Key::ArrowLeft);
        rig.press_with(Modifiers::NONE, Key::Enter);
        assert!(
            !rig.app()
                .background
                .iter()
                .any(|it| it.session_id.as_ref() == Some(&id))
        );
        assert_eq!(open_windows(&rig), 0);
        assert!(!main_shows(&rig, OWN_WINDOW_NOTE) && main_shows(&rig, PROMPT_LABEL));
    }
}

/// Whether the main window asks about deleting a project.
fn is_asked(rig: &Rig) -> bool {
    let dialog = (Role::Dialog, "Delete project?");
    let mut dialogs = rig.harness.query_all_by_role_and_label(dialog.0, dialog.1);
    dialogs.next().is_some()
}

/// The question is asked in the main window, where the sessions list is, and the
/// window of the deleted session is gone with its project.
#[test]
fn a_deleted_project_closes_the_windows_of_its_sessions() {
    for is_selected in [false, true] {
        let mut rig = rig();
        let folders = ["gone", "other"].map(|name| {
            let folder = rig.dir.path().join(name);
            std::fs::create_dir_all(folder.join(".git")).expect("checkout");
            folder.canonicalize().expect("folder")
        });
        let [id, other] = folders.each_ref().map(|folder| {
            let mut id = None;
            rig.act(|app| {
                app.open_new_session_in(folder.clone()).expect("session");
                id = app.session.session_id.clone();
            });
            id.expect("id")
        });
        let window = rig.tear_off_session(&id);
        select(&mut rig, if is_selected { &id } else { &other });
        let project = rig.app().storage.session_project_id(&id).expect("read");
        let project = project.expect("a project");
        rig.act(|app| {
            app.open_row_action(RowAction::DeleteProject {
                project_id: project.clone(),
                name: "gone".to_string(),
                contents: Arc::default(),
                asks_sessions: false,
                round: 0,
            });
        });
        rig.steps(5);
        assert!(is_asked(&rig));
        // The other window only says that the main one waits.
        rig.press_in(&window, Modifiers::NONE, Key::ArrowLeft);
        rig.press_in(&window, Modifiers::NONE, Key::Enter);
        assert!(is_asked(&rig));
        for _ in 0..2 {
            rig.press_with(Modifiers::NONE, Key::ArrowLeft);
            rig.press_with(Modifiers::NONE, Key::Enter);
        }
        rig.steps(5);

        assert_eq!(open_windows(&rig), 0, "{}", rig.app().status);
        assert_eq!(selected(&rig), Some(other));
        assert!(!main_shows(&rig, OWN_WINDOW_NOTE) && main_shows(&rig, PROMPT_LABEL));
        let storage = Arc::clone(&rig.app().storage);
        assert!(storage.get_session(&id).expect("read").is_none());
        let listed = storage.list_projects().expect("projects");
        assert!(!listed.iter().any(|it| it.id == project));
    }
}

#[test]
fn a_closed_session_closes_its_window() {
    let (mut rig, ..) = rig_with_window();
    rig.command("/session close");
    assert_eq!(open_windows(&rig), 0);
    assert!(main_shows(&rig, "message of a"));
}

#[test]
fn an_archived_session_closes_its_window() {
    let (mut rig, ..) = rig_with_window();
    rig.command("/session archive");
    assert_eq!(open_windows(&rig), 0, "{}", rig.app().status);
}

#[test]
fn a_renamed_session_renames_its_window() {
    let (mut rig, _, window) = rig_with_window();
    rig.command("/name The parser");
    let title = rig.windows.title(viewport_id(&window));
    assert_eq!(title, "codemason - The parser");
    rig.act(|app| ask_password(app, "b"));
    rig.steps(3);
    let title = rig.windows.title(viewport_id(&window));
    assert_eq!(title, "codemason - The parser (answer needed)");
}

/// The events that move the pointer to `at` and turn the wheel up to the start.
fn wheel_up(at: Pos2) -> [Event; 2] {
    [
        Event::PointerMoved(at),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 100_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// The press or release of `button` at `pos`.
fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn each_window_keeps_its_scroll_position_and_selection() {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    change(&mut rig, [&ids[0], &ids[1]], |view, id| {
        let message = |i| Message::user_text(id, format!("message {i}"));
        view.messages = (0..80).map(message).collect();
    });
    let [a, b] = [&ids[0], &ids[1]].map(|id| viewport_id(rig.tear_off_session(id)));
    let is_at_start = |rig: &Rig| [a, b].map(|id| rig.windows.has_label(id, "message 0"));
    assert_eq!(is_at_start(&rig), [false, false]);
    for event in wheel_up(pos2(300.0, 300.0)) {
        rig.windows.push(a, event);
    }
    rig.steps(10);
    assert_eq!(is_at_start(&rig), [true, false]);

    // Text selected in the window of `b` stays while the others are worked in.
    let label = rig
        .windows
        .rect(b, egui::accesskit::Role::Label, "message 79");
    let (from, to) = (label.left_center() + vec2(1.0, 0.0), label.right_center());
    for event in [
        Event::PointerMoved(from),
        button(from, PointerButton::Primary, true),
        Event::PointerMoved(to),
        button(to, PointerButton::Primary, false),
    ] {
        rig.windows.push(b, event);
        rig.steps(1);
    }
    rig.type_in(WindowKey::Session(ids[0].clone()), "typed");
    rig.type_text("typed");
    assert_eq!(is_at_start(&rig), [true, false]);
    // Ctrl+C copies the selection in the one window, and arms quitting in the other.
    let copy = |rig: &mut Rig, window| {
        // The key is held over the frame.
        for event in [Event::ModifiersChanged(CTRL), Event::Copy] {
            rig.windows.push(window, event);
        }
        rig.steps(1);
        let released = Event::ModifiersChanged(Modifiers::NONE);
        rig.windows.push(window, released);
        rig.steps(2);
    };
    copy(&mut rig, b);
    assert!(!rig.app().quit_armed, "the text is still selected");
    copy(&mut rig, a);
    assert!(rig.app().quit_armed, "nothing is selected here");
}

#[test]
fn an_idle_window_asks_for_no_redraw() {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    let windows = [&ids[0], &ids[2]].map(|id| viewport_id(rig.tear_off_session(id)));
    // The cursor of the window with the focus of the desktop blinks.
    for window in windows {
        rig.windows.set_focused(window, false);
    }
    rig.step_until("nothing runs", |app| !app.has_pending_work());
    rig.steps(20);
    for window in windows {
        let delay = rig.windows.repaint_delay(window);
        assert!(delay >= Duration::from_secs(1), "{delay:?}");
        let frames = rig.windows.frames(window);
        for _ in 0..3 {
            rig.wait_without_main();
        }
        assert_eq!(rig.windows.frames(window), frames);
    }
}

#[test]
fn nothing_stays_entered() {
    let mut rig = rig();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&a);
    rig.windows
        .push(viewport_id(&window), Event::Text("x".to_string()));
    rig.harness.step();
    rig.windows.draw_waiting(&rig.harness.ctx, 0.25);
    assert_eq!(selected(&rig), Some(b));
    let entered = rig.app_mut().enter_session(&a);
    rig.app_mut()
        .leave_session(entered.expect("nothing is entered"));
}

#[test]
fn a_window_goes_on_without_the_main_one() {
    let mut rig = rig();
    let [a, _] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&a);
    rig.wait_without_main();
    let id = viewport_id(&window);
    rig.windows.push(id, Event::Text("typed".to_string()));
    rig.wait_without_main();
    assert_eq!(draft(&rig, &a), "typed");
    rig.windows.commands(id);
    rig.windows.ask_to_close(id);
    rig.wait_without_main();
    let commands = rig.windows.commands(id);
    assert!(commands.contains(&ViewportCommand::Minimized(true)));
    rig.steps(5);
    assert_eq!(open_windows(&rig), 0);
}

// ----------------------------------------------------------- the whole tab

#[test]
fn a_session_that_is_not_stored_yet_is_stored_first() {
    let mut rig = rig();
    assert_eq!(selected(&rig), None);
    rig.type_text("the draft");
    rig.ask_shell(|shell, ctx| shell.tear_off_transcript(ctx, None));
    let id = selected(&rig).expect("it is stored");
    assert_eq!(rig.app().session_windows(), std::slice::from_ref(&id));
    assert_eq!(draft(&rig, &id), "the draft");
    let window = viewport_id(WindowKey::Session(id));
    let role = egui::accesskit::Role::MultilineTextInput;
    let prompt = rig.windows.value(window, role, PROMPT_LABEL);
    assert_eq!(prompt.as_deref(), Some("the draft"));
}

#[test]
fn a_session_that_cannot_be_stored_gets_no_window() {
    let mut rig = rig();
    rig.type_text("the draft");
    rig.act(|app| {
        let connection = app.storage.conn_lock_for_test().expect("storage");
        let refuse = "PRAGMA query_only = ON";
        connection.execute_batch(refuse).expect("pragma");
    });
    rig.ask_shell(|shell, ctx| shell.tear_off_transcript(ctx, None));
    assert_eq!(selected(&rig), None);
    assert_eq!(open_windows(&rig), 0);
    assert!(
        rig.app().status.starts_with("error: "),
        "{}",
        rig.app().status
    );
    assert_eq!(rig.app().session.input, "the draft");
}

// --------------------------------------------------------- the menu of a window

#[test]
fn the_menu_of_a_window_acts_on_its_prompt() {
    let mut rig = rig();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    rig.type_text("draft of b");
    let window = rig.tear_off_session(&a);
    let id = viewport_id(&window);
    rig.type_in(&window, "draft of a");
    rig.press_in(&window, CTRL, Key::A);
    rig.windows.right_click(id, |label| label == PROMPT_LABEL);
    rig.steps(3);
    assert!(rig.windows.has_label(id, CONTEXT_MENU_LABEL));
    assert!(!main_shows(&rig, CONTEXT_MENU_LABEL));
    rig.click_in(&window, "Cut");
    rig.steps(3);
    assert!(!rig.windows.has_label(id, CONTEXT_MENU_LABEL));
    assert_eq!(
        (draft(&rig, &a), draft(&rig, &b)),
        (String::new(), "draft of b".into())
    );

    // Escape closes the menu, and does not stop the turn of any session.
    let cancel = Arc::new(AtomicBool::new(false));
    change(&mut rig, [&a, &b], |view, _| {
        view.is_processing = true;
        view.cancel_flag = Some(Arc::clone(&cancel));
    });
    rig.windows.right_click(id, |label| label == PROMPT_LABEL);
    rig.steps(3);
    rig.press_in(&window, Modifiers::NONE, Key::Escape);
    assert!(!rig.windows.has_label(id, CONTEXT_MENU_LABEL));
    assert!(!cancel.load(Ordering::Relaxed));
}

#[test]
fn no_transcript_menu_opens_under_an_overlay() {
    let mut rig = rig();
    open_sessions(&mut rig, ["a", "b"]);
    let at = rig.harness.get_by_label("message of b").rect().center();
    // The harness draws a frame for each event, so the pointer is there before.
    rig.harness.event(Event::PointerMoved(at));
    rig.steps(1);
    let right_click = |rig: &mut Rig| {
        for pressed in [true, false] {
            let event = button(at, PointerButton::Secondary, pressed);
            rig.harness.event(event);
            rig.steps(1);
        }
    };
    right_click(&mut rig);
    assert!(rig.app().context_menu.is_some(), "without an overlay");
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.app().context_menu.is_none());

    // The press comes in the frame after the one that has opened the overlay.
    about::open(&rig.harness.ctx);
    rig.steps(1);
    right_click(&mut rig);
    assert!(about::is_open(&rig.harness.ctx));
    assert!(rig.app().context_menu.is_none(), "under the overlay");
}

/// A session that waits for a permission is not answered from its window, which
/// does not show the question yet.
#[test]
fn a_window_answers_no_question_that_it_does_not_show() {
    let (mut rig, id, window) = rig_with_window();
    rig.act(|app| {
        app.session.permission_queue.push_back(PermissionRequest {
            id: "permission".to_string(),
            session_id: id.clone(),
            permission: "bash".to_string(),
            patterns: vec!["ls".to_string()],
            metadata: serde_json::Value::Null,
            tool_call_id: None,
        });
    });
    rig.steps(5);
    for key in [Key::Y, Key::Enter, Key::Escape] {
        rig.press_in(&window, Modifiers::NONE, key);
    }
    let waiting = view(&rig, &id, |view| view.permission_queue.len());
    assert_eq!(waiting, 1);
}

// ------------------------------------------------------- half-written answers

/// A session that is asked for a password, with a part of it typed.
fn rig_with_password() -> (Rig, [String; 2]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["other", "asking"]);
    rig.act(|app| ask_password(app, &ids[1]));
    rig.steps(5);
    rig.harness.get_by_label(ANSWER_LABEL).click();
    rig.steps(3);
    rig.type_text("hunter2");
    assert_eq!(password(&rig, &ids[1]).as_deref(), Some("hunter2"));
    (rig, ids)
}

/// What egui still holds of the password that session `id` was asked for.
fn password(rig: &Rig, id: &str) -> Option<String> {
    held_state_for_test(&rig.harness.ctx, id, "password").0
}

#[test]
fn a_question_that_is_over_leaves_no_password() {
    let (mut rig, [_, asking]) = rig_with_password();
    rig.act(|app| app.session.questions.clear());
    rig.steps(2);
    assert_eq!(password(&rig, &asking), None);
}

#[test]
fn a_closed_session_leaves_no_password() {
    let (mut rig, [other, asking]) = rig_with_password();
    // It is only parked: the person can go on with the answer.
    select(&mut rig, &other);
    assert_eq!(password(&rig, &asking).as_deref(), Some("hunter2"));

    select(&mut rig, &asking);
    rig.act(|app| app.close_focused_session().expect("close"));
    rig.steps(2);
    assert_eq!(password(&rig, &asking), None);
}

//! The dialog that any key closes, `Provider configured`: what a person types over it
//! is not lost, through the whole window.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
#[allow(dead_code)]
mod support;

use std::time::Duration;

use codemason_app_core::app::{
    App, PERMISSION_ANSWER_DELAY, PendingQuestion, ProviderSetupStep, QuestionRequest,
};
use codemason_config::permission::PermissionRequest;
use codemason_gui::panel_windows::viewport_id;
use egui::{Event, ImeEvent, Key, Modifiers};
use rig::{CTRL, Rig, draft, open_sessions, press, rig};

/// The last step of the provider setup.
fn done() -> ProviderSetupStep {
    ProviderSetupStep::Done {
        provider_name: "Ollama".to_string(),
        model_name: Some("acme-coder".to_string()),
    }
}

/// The main window with one session, `text` in its prompt, and the dialog on the screen.
fn rig_with_dialog(text: &str) -> (Rig, String) {
    let mut rig = rig();
    let [id] = open_sessions(&mut rig, ["a"]);
    if !text.is_empty() {
        rig.type_text(text);
    }
    assert_eq!(draft(&rig, &id), text);
    rig.act(|app| app.provider_setup = Some(done()));
    rig.steps(3);
    assert!(is_open(&rig));
    (rig, id)
}

/// The dialog in the window of a session, which is returned with its session.
fn rig_with_dialog_in_window() -> (Rig, String, egui::ViewportId) {
    let mut rig = rig();
    let [id, _] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&id);
    rig.type_in(&window, "/provider");
    rig.press_in(&window, Modifiers::NONE, Key::Enter);
    rig.act(|app| app.provider_setup = Some(done()));
    rig.steps(3);
    let window = viewport_id(&window);
    assert!(rig.windows.has_label(window, "Provider configured"));
    (rig, id, window)
}

fn is_open(rig: &Rig) -> bool {
    rig.app().provider_setup.is_some()
}

/// Lets `events` arrive in one frame of the main window, as a key press and its text
/// do. The harness would give each event a frame of its own.
fn push(rig: &mut Rig, events: impl IntoIterator<Item = Event>) {
    rig.harness.input_mut().events.extend(events);
}

/// [`push`], and draws the frame and some more.
fn at_once(rig: &mut Rig, events: impl IntoIterator<Item = Event>) {
    push(rig, events);
    rig.steps(4);
}

/// The press of the key of a character, and the text it types.
fn typed(key: Key, text: &str) -> [Event; 2] {
    [press(Modifiers::NONE, key), Event::Text(text.to_string())]
}

fn permission(session: &str) -> PermissionRequest {
    PermissionRequest {
        id: "request".to_string(),
        session_id: session.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    }
}

#[test]
fn test_any_key_dialog_a_character_closes_it_and_is_typed_once() {
    for before in ["", "draft "] {
        let (mut rig, id) = rig_with_dialog(before);
        for (key, text) in [(Key::A, "a"), (Key::B, "b"), (Key::C, "c")] {
            at_once(&mut rig, typed(key, text));
            assert!(!is_open(&rig), "{text} left it open");
        }
        assert_eq!(draft(&rig, &id), format!("{before}abc"));
    }
}

#[test]
fn test_any_key_dialog_a_character_is_no_key_of_the_session_list() {
    let (mut rig, id) = rig_with_dialog("");
    rig.act(|app| app.sidebar.focused = true);
    rig.steps(1);
    at_once(&mut rig, typed(Key::N, "n"));
    assert!(!is_open(&rig));
    assert_eq!(draft(&rig, &id), "n");
}

#[test]
fn test_any_key_dialog_fast_typing_in_one_frame_arrives_whole() {
    let (mut rig, id) = rig_with_dialog("");
    let events = [
        typed(Key::A, "a"),
        typed(Key::Space, " "),
        typed(Key::B, "B"),
    ];
    at_once(&mut rig, events.into_iter().flatten());
    assert!(!is_open(&rig));
    assert_eq!(draft(&rig, &id), "a B");
}

/// Only the space that closes the dialog is dropped, in the window of a session too.
#[test]
fn test_any_key_dialog_a_space_drops_itself_only() {
    let space = typed(Key::Space, " ");
    let events = [
        space.clone(),
        typed(Key::A, "a"),
        // The text counts, not the key: this is typed so on some keyboards.
        typed(Key::Q, "@"),
        space.clone(),
        space,
    ];
    let (mut rig, id) = rig_with_dialog("");
    at_once(&mut rig, events.concat());
    assert!(!is_open(&rig));
    assert_eq!(draft(&rig, &id), "a@  ");
    // Only one rig at a time holds the test config.
    drop(rig);

    let (mut rig, id, window) = rig_with_dialog_in_window();
    for event in events.concat() {
        rig.windows.push(window, event);
    }
    rig.steps(4);
    assert!(!is_open(&rig));
    assert_eq!(draft(&rig, &id), "a@  ", "in a window");
}

#[test]
fn test_any_key_dialog_a_pasted_space_arrives() {
    let (mut rig, id) = rig_with_dialog("draft");
    at_once(&mut rig, [Event::Paste(" ".to_string())]);
    assert!(!is_open(&rig));
    assert_eq!(draft(&rig, &id), "draft ");
}

#[test]
fn test_any_key_dialog_keys_without_a_character_only_close_it() {
    let keys: [(&str, Vec<Event>); 9] = [
        ("Enter", vec![press(Modifiers::NONE, Key::Enter)]),
        ("Esc", vec![press(Modifiers::NONE, Key::Escape)]),
        ("Space", typed(Key::Space, " ").to_vec()),
        ("Tab", vec![press(Modifiers::NONE, Key::Tab)]),
        ("Left", vec![press(Modifiers::NONE, Key::ArrowLeft)]),
        ("Up", vec![press(Modifiers::NONE, Key::ArrowUp)]),
        ("Backspace", vec![press(Modifiers::NONE, Key::Backspace)]),
        ("Ctrl+K", vec![press(CTRL, Key::K)]),
        // The desktop sends the letter with an Alt chord too.
        (
            "Alt+L",
            vec![press(Modifiers::ALT, Key::L), Event::Text("l".to_string())],
        ),
    ];
    for (name, events) in keys {
        let (mut rig, id) = rig_with_dialog("draft");
        let messages = rig.app().session.messages.len();
        let shows_log = rig.app().show_log;
        at_once(&mut rig, events);
        assert!(!is_open(&rig), "{name} left it open");
        assert_eq!(draft(&rig, &id), "draft", "{name}");
        assert_eq!(rig.app().session.messages.len(), messages, "{name} sent it");
        assert_eq!(rig.app().show_log, shows_log, "{name} acts as well");
    }
}

#[test]
fn test_any_key_dialog_a_paste_and_composed_text_arrive_whole() {
    let paste = "two words\nand a line";
    let texts: [(Vec<Event>, &str); 4] = [
        (vec![Event::Paste(paste.to_string())], paste),
        (
            vec![Event::Ime(ImeEvent::Commit("\u{65e5}\u{672c}".to_string()))],
            "\u{65e5}\u{672c}",
        ),
        // A dead key has typed it: no press belongs to it.
        (vec![Event::Text("\u{ea}".to_string())], "\u{ea}"),
        // AltGr+Q, as Windows reports it.
        (
            vec![
                press(CTRL | Modifiers::ALT, Key::Q),
                Event::Text("@".to_string()),
            ],
            "@",
        ),
    ];
    for (events, text) in texts {
        let (mut rig, id) = rig_with_dialog("");
        at_once(&mut rig, events);
        assert!(!is_open(&rig), "{text} left it open");
        assert_eq!(draft(&rig, &id), text);
    }
}

#[test]
fn test_any_key_dialog_in_the_window_of_a_session() {
    let mut rig = rig();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&a);
    rig.type_in(&window, "/provider");
    rig.press_in(&window, Modifiers::NONE, Key::Enter);
    assert!(is_open(&rig), "the command opens the setup");
    rig.act(|app| app.provider_setup = Some(done()));
    rig.steps(3);
    let id = viewport_id(&window);
    assert!(rig.windows.has_label(id, "Provider configured"));

    // The main window waits: what is typed there does nothing.
    at_once(&mut rig, typed(Key::X, "x"));
    assert!(is_open(&rig));

    rig.press_in(&window, Modifiers::NONE, Key::A);
    assert!(!is_open(&rig));
    rig.press_in(&window, Modifiers::NONE, Key::B);
    assert_eq!(draft(&rig, &a), "ab");
    assert_eq!(draft(&rig, &b), "");
}

/// A permission request comes up over the dialog together with a key that would
/// allow it, or in the frame after that key has closed the dialog.
#[test]
fn test_any_key_dialog_a_character_answers_no_permission() {
    for arrives_with_key in [true, false] {
        let (mut rig, id) = rig_with_dialog("");
        rig.app_mut()
            .advance_permission_clock_for_tests(Duration::ZERO);
        let ask = |app: &mut App| {
            app.session.permission_queue.push_back(permission(&id));
            // It is no protection here that a new request takes no answer yet.
            app.advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
        };
        if arrives_with_key {
            rig.act(ask);
            at_once(&mut rig, typed(Key::Y, "y"));
        } else {
            push(&mut rig, typed(Key::Y, "y"));
            rig.harness.step();
            rig.act(ask);
            rig.steps(4);
        }
        assert_eq!(
            rig.app().session.permission_queue.len(),
            1,
            "with the key: {arrives_with_key}"
        );
    }
}

#[test]
fn test_any_key_dialog_a_character_answers_no_question() {
    let (mut rig, id) = rig_with_dialog("");
    rig.app_mut()
        .advance_permission_clock_for_tests(Duration::ZERO);
    let question = PendingQuestion::new(QuestionRequest {
        id: "question".to_string(),
        session_id: id.clone(),
        question: "Which one?".to_string(),
        options: vec!["first".to_string(), "second".to_string()],
        default_index: None,
        expire_at_ms: None,
        secret: false,
    });
    rig.act(|app| {
        app.session.questions.push(question);
        app.advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
    });
    at_once(&mut rig, typed(Key::Num1, "1"));
    assert!(!is_open(&rig));
    assert_eq!(rig.app().session.questions.len(), 1);
    assert_eq!(draft(&rig, &id), "1");
}

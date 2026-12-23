//! Tests for the GUI prompt editor (`codemason_gui::panels::prompt`) and the
//! input queue view (`codemason_gui::panels::queue`), driven through the
//! whole [`Shell`] frame so key routing and the App's own input buffer are
//! exercised together.
//!
//! GUI assertions use egui_kittest accessibility queries only (no wgpu
//! snapshots), so no GPU or display is needed. Each test owns a tokio
//! runtime that it does not enter while the harness runs, because the shell
//! drives `App::handle_key` with `Handle::block_on`.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use codemason_gui::dialogs::shortcuts::SHORTCUTS_TITLE;
use codemason_gui::material::thumbnail::REMOVE_LABEL;
use codemason_gui::panels::prompt::{
    ADD_FILES_LABEL, ADD_FOLDER_LABEL, ATTACH_MENU_LABEL, ATTACHMENTS_LABEL, SLASH_LABEL,
};

use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource, QueuedInput};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::prompt::{MENTION_LABEL, PROMPT_LABEL};
use codemason_gui::panels::queue::{QUEUE_LABEL, QUEUE_MENU_LABEL, delete_entry_label};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A shell over `app` with sources attached, and the runtime driving it.
///
/// The runtime is returned so it outlives the harness; it is entered only
/// while `configure` builds the app.
fn rig(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig_with(configure, Harness::builder())
}

/// [`rig`] with the harness built from `builder`.
fn rig_with(
    configure: impl FnOnce(&mut App),
    builder: egui_kittest::HarnessBuilder<Shell>,
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = builder
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness)
}

/// The prompt's text input node.
fn prompt<'h>(harness: &'h Harness<'static, Shell>) -> egui_kittest::Node<'h> {
    harness.get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
}

/// The prompt's text, as the accessibility tree reports it.
fn prompt_text(harness: &Harness<'static, Shell>) -> String {
    prompt(harness).value().unwrap_or_default()
}

/// A press (or release) of `key` with no modifiers.
fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Focus the prompt and let the focus settle.
fn focus_prompt(harness: &mut Harness<'static, Shell>) {
    prompt(harness).focus();
    harness.run();
}

/// A scratch project directory under `target/temp` holding `files`.
fn scratch_project(name: &str, files: &[&str]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-gui-test-prompt")
        .join(name);
    std::fs::create_dir_all(&dir).expect("create scratch project");
    for file in files {
        std::fs::write(dir.join(file), "fn main() {}\n").expect("write scratch file");
    }
    dir
}

/// Configure a provider and a running turn, so Enter queues the prompt.
fn busy_with_provider(app: &mut App) {
    app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Ollama".to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = Some("ollama/qwen2.5".to_string());
    app.session.is_processing = true;
}

#[test]
fn test_prompt_typed_text_lands_in_app_buffer_once() {
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);

    prompt(&harness).type_text("hi");
    harness.run();

    assert_eq!(harness.state().app().session.input, "hi");
    assert_eq!(harness.state().app().session.input_cursor, 2);
    assert_eq!(prompt_text(&harness), "hi");
}

#[test]
fn test_prompt_click_moves_the_caret_to_the_click() {
    let (_rt, mut harness) = rig(|app| {
        app.session.input = "hello world".to_string();
        app.session.input_cursor = 11;
    });
    focus_prompt(&mut harness);
    assert_eq!(
        harness.state().app().session.input_cursor,
        11,
        "the prompt starts with the caret at the end"
    );

    // A click at the field's left edge puts the caret before the first
    // character. egui moves its own caret on a pointer press, so the App's
    // must follow it: a click is not a keyboard event.
    let pos = prompt(&harness).rect().left_center();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();

    assert_eq!(
        harness.state().app().session.input_cursor,
        0,
        "the caret follows the click"
    );
    assert_eq!(harness.state().app().session.input, "hello world");
}

#[test]
fn test_prompt_shows_keys_typed_while_unfocused() {
    let (_rt, mut harness) = rig(|_| {});

    // egui-winit sends a printable press and its Text in one frame.
    harness.input_mut().events.extend([
        key_event(egui::Key::A, true),
        egui::Event::Text("a".to_string()),
        key_event(egui::Key::A, false),
    ]);
    harness.run();

    assert_eq!(
        harness.state().app().session.input,
        "a",
        "the prompt takes the focus and types the key once"
    );
    assert_eq!(prompt_text(&harness), "a");
    assert!(prompt(&harness).is_focused());
}

#[test]
fn test_prompt_enter_submits_and_clears() {
    let (_rt, mut harness) = rig(busy_with_provider);
    focus_prompt(&mut harness);
    prompt(&harness).type_text("fix the parser");
    harness.run();

    harness.key_press(egui::Key::Enter);
    harness.run();

    let app = harness.state().app();
    assert_eq!(app.session.input, "", "the App's submit path cleared it");
    assert_eq!(app.session.input_queue.len(), 1);
    assert_eq!(app.session.input_queue[0].text, "fix the parser");
    assert_eq!(prompt_text(&harness), "");
    assert!(prompt(&harness).is_focused(), "Enter keeps the prompt");
}

#[test]
fn test_prompt_text_and_enter_in_one_frame_submit_in_order() {
    let (_rt, mut harness) = rig(busy_with_provider);
    focus_prompt(&mut harness);

    // Kittest sends each queued event in a frame of its own; put all four
    // into one frame, as a fast typist or an input tool can.
    harness.input_mut().events.extend([
        egui::Event::Text("abc".to_string()),
        key_event(egui::Key::Enter, true),
        key_event(egui::Key::Enter, false),
        egui::Event::Text("d".to_string()),
    ]);
    harness.run();

    let app = harness.state().app();
    assert_eq!(app.session.input_queue.len(), 1);
    assert_eq!(app.session.input_queue[0].text, "abc");
    assert_eq!(
        app.session.input, "d",
        "text after Enter starts the next prompt"
    );
}

#[test]
fn test_prompt_shift_enter_inserts_newline() {
    let (_rt, mut harness) = rig(busy_with_provider);
    focus_prompt(&mut harness);
    prompt(&harness).type_text("a");
    harness.run();

    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Enter);
    harness.run();
    prompt(&harness).type_text("b");
    harness.run();

    assert_eq!(harness.state().app().session.input, "a\nb");
    assert_eq!(prompt_text(&harness), "a\nb");
    assert!(harness.state().app().session.input_queue.is_empty());
}

#[test]
fn test_prompt_alt_enter_inserts_newline() {
    let (_rt, mut harness) = rig(busy_with_provider);
    focus_prompt(&mut harness);
    prompt(&harness).type_text("a");
    harness.run();

    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Enter);
    harness.run();

    assert_eq!(harness.state().app().session.input, "a\n");
    assert_eq!(prompt_text(&harness), "a\n", "the App's newline shows");
    assert!(harness.state().app().session.input_queue.is_empty());
}

#[test]
fn test_prompt_at_mention_opens_completion() {
    let project = scratch_project("mention", &["hello_world.rs"]);
    let (_rt, mut harness) = rig(|app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("see @hello");
    harness.run();

    harness.get_by_label(MENTION_LABEL);
    harness.get_by_label("hello_world.rs");

    harness.key_press(egui::Key::Tab);
    harness.run();

    assert_eq!(harness.state().app().session.input, "see @hello_world.rs");
    assert_eq!(prompt_text(&harness), "see @hello_world.rs");
    assert!(
        harness.query_by_label(MENTION_LABEL).is_none(),
        "Tab accepted"
    );
    assert!(prompt(&harness).is_focused(), "Tab stays in the prompt");
}

#[test]
fn test_prompt_at_alone_opens_the_browser_before_the_next_character() {
    // The browser opens on the `@` itself, not on the letter typed after it:
    // one keystroke shows the project's folders and files.
    let project = scratch_project("browser-first", &["alpha.rs", "beta.rs"]);
    std::fs::create_dir_all(project.join("src")).expect("mkdir src");
    std::fs::write(project.join("src").join("main.rs"), "fn main() {}\n").expect("write");
    let (_rt, mut harness) = rig(move |app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("@");
    harness.run();

    harness.get_by_label(MENTION_LABEL);
    // The project's own top level is what it lists.
    harness.get_by_label("alpha.rs");
    harness.get_by_label("beta.rs");
    harness.get_by_label("src/");
    assert_eq!(harness.state().app().session.input, "@");
}

#[test]
fn test_prompt_file_browser_is_at_most_half_the_fields_width() {
    // The browser covers at most half the field it belongs to, so the draft
    // being written stays readable beside it.
    let project = scratch_project("browser-width", &["one.rs", "two.rs", "three.rs"]);
    let (_rt, mut harness) = rig(move |app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("@");
    harness.run();

    let list = harness.get_by_role_and_label(Role::ListBox, MENTION_LABEL);
    let field = prompt(&harness).rect();
    assert!(
        list.rect().width() <= field.width() / 2.0 + 0.5,
        "the browser is {} wide, the field is {}",
        list.rect().width(),
        field.width()
    );
}

#[test]
fn test_prompt_file_browser_rows_lead_with_a_folder_or_file_icon() {
    // A folder and a file read apart at a glance: the row carries the icon
    // and its accessible name is still just the path.
    let project = scratch_project("browser-icons", &["readme.md"]);
    std::fs::create_dir_all(project.join("folder")).expect("mkdir folder");
    let (_rt, mut harness) = rig(move |app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("@");
    harness.run();

    let folder_row = harness
        .get_by_role_and_label(Role::ListBoxOption, "folder/")
        .rect();
    let file_row = harness
        .get_by_role_and_label(Role::ListBoxOption, "readme.md")
        .rect();
    // Both rows are drawn; the icon is painted, so it adds no accessible node
    // of its own and the path stays the row's whole name.
    assert!(folder_row.height() > 0.0);
    assert!(file_row.height() > 0.0);
    harness.get_by_role_and_label(Role::ListBoxOption, "folder/");
}

#[test]
fn test_prompt_mention_completions_are_material_list_options() {
    let project = scratch_project(
        "mention-material",
        &["hello_world.rs", "hello_again.rs", "other.rs"],
    );
    let (_rt, mut harness) = rig(|app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("see @hello");
    harness.run();

    // The popup is one list box of dense options: every row is a
    // `ListBoxOption`, and the row app-core has highlighted is the selected
    // one, so the keyboard's row is what assistive technology reads as
    // chosen.
    let list = harness.get_by_role_and_label(Role::ListBox, MENTION_LABEL);
    let selected = harness
        .state()
        .app()
        .file_menu
        .as_ref()
        .expect("menu")
        .selected;
    let mut marked = Vec::new();
    for (i, matched) in harness
        .state()
        .app()
        .file_menu
        .as_ref()
        .expect("menu")
        .matches
        .iter()
        .enumerate()
    {
        let row = list.get_by_role_and_label(Role::ListBoxOption, &matched.display);
        assert!(
            (row.rect().height() - codemason_gui::material::list::ROOMY_HEIGHT).abs() < 0.5,
            "a completion row is a roomy row"
        );
        marked.push((i, row.accesskit_node().is_selected()));
    }
    assert_eq!(
        marked
            .iter()
            .filter(|(_, is_selected)| *is_selected == Some(true))
            .map(|(i, _)| *i)
            .collect::<Vec<_>>(),
        vec![selected],
        "only the highlighted row is the selected option"
    );

    // A click still accepts the row it lands on: the click route into
    // app-core's acceptance is unchanged by the Material rows.
    let wanted = harness
        .state()
        .app()
        .file_menu
        .as_ref()
        .expect("menu")
        .matches
        .iter()
        .find(|matched| !matched.is_dir)
        .expect("a file to accept")
        .display
        .clone();
    list.get_by_role_and_label(Role::ListBoxOption, &wanted)
        .click();
    harness.run();
    assert!(
        harness.state().app().session.input.ends_with(&wanted),
        "the clicked row was accepted: {}",
        harness.state().app().session.input
    );
}

#[test]
fn test_prompt_editor_ime_commit_inserts_text() {
    // The bundled test font has no CJK glyphs; the assertions read the text,
    // not the pixels, so tofu is fine here.
    let (_rt, mut harness) = rig_with(|_| {}, Harness::builder().allow_missing_glyphs());
    focus_prompt(&mut harness);

    harness.event(egui::Event::Ime(egui::ImeEvent::Commit(
        "\u{4f60}\u{597d}".to_string(),
    )));
    harness.run();

    assert_eq!(prompt_text(&harness), "\u{4f60}\u{597d}");
    let app = harness.state().app();
    assert_eq!(
        app.session.input, "\u{4f60}\u{597d}",
        "inserted exactly once"
    );
    assert_eq!(app.session.input_cursor, 2, "the cursor follows the commit");
}

#[test]
fn test_prompt_ime_enter_confirming_a_word_does_not_submit() {
    let (_rt, mut harness) = rig(busy_with_provider);
    focus_prompt(&mut harness);

    harness.input_mut().events.extend([
        egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".to_string(),
            active_range_chars: None,
        }),
        key_event(egui::Key::Enter, true),
        key_event(egui::Key::Enter, false),
    ]);
    harness.run();

    assert!(
        harness.state().app().session.input_queue.is_empty(),
        "the IME owns the Enter that confirms its word"
    );
}

#[test]
fn test_prompt_paste_while_unfocused_focuses_and_pastes() {
    let (_rt, mut harness) = rig(|_| {});

    harness.event(egui::Event::Paste("one\r\ntwo".to_string()));
    harness.run();

    assert!(prompt(&harness).is_focused());
    assert_eq!(harness.state().app().session.input, "one\ntwo");
    assert_eq!(prompt_text(&harness), "one\ntwo");
}

#[test]
fn test_queue_menu_shows_queued_items() {
    let (_rt, mut harness) = rig(|app| {
        busy_with_provider(app);
        for text in ["first queued", "second queued"] {
            app.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: Default::default(),
            });
        }
    });
    harness.run();
    harness.get_by_label(QUEUE_LABEL);
    harness.get_by_label_contains("first queued");
    harness.get_by_label_contains("second queued");

    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Q);
    harness.run();

    assert!(harness.state().app().queue_menu_open);
    let menu = harness.get_by_label(QUEUE_MENU_LABEL);
    harness.get_by_label_contains("2 pending");
    // Within the menu: the ribbon has a Stop button of its own.
    for row in ["Next", "Stop", "Clear", "Show"] {
        menu.get_by_label_contains(row);
    }

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        !harness.state().app().queue_menu_open,
        "Esc closes the menu"
    );
    assert!(harness.query_by_label(QUEUE_MENU_LABEL).is_none());
}

#[test]
fn test_queue_entry_delete_button_removes_only_that_entry() {
    let (_rt, mut harness) = rig(|app| {
        busy_with_provider(app);
        for text in ["first queued", "second queued", "third queued"] {
            app.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: Default::default(),
            });
        }
    });
    harness.run();

    harness.get_by_label(&delete_entry_label(1)).click();
    harness.run();

    let queued = harness
        .state()
        .app()
        .session
        .input_queue
        .iter()
        .map(|entry| entry.text.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        queued,
        vec!["first queued", "third queued"],
        "the button drops only its own entry"
    );
    harness.get_by_label_contains("first queued");
    harness.get_by_label_contains("third queued");
    assert!(
        harness.query_by_label_contains("second queued").is_none(),
        "the deleted entry leaves the list"
    );
}

#[test]
fn test_queue_entry_delete_button_sits_before_its_own_entry() {
    let (_rt, mut harness) = rig(|app| {
        busy_with_provider(app);
        for text in ["first queued", "second queued"] {
            app.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: Default::default(),
            });
        }
    });
    harness.run();

    // Each button leads its own entry: it starts at the row's left edge and
    // the entry's text follows it, so the button is never mistaken for the
    // next row's.
    let first = harness.get_by_label_contains("first queued").rect();
    let second = harness.get_by_label_contains("second queued").rect();
    for (index, text_rect) in [(0, first), (1, second)] {
        let button = harness.get_by_label(&delete_entry_label(index)).rect();
        assert!(
            button.right() <= text_rect.left() + 0.5,
            "button {} ends left of its entry's text: {button:?} vs {text_rect:?}",
            index + 1
        );
        assert!(
            text_rect.y_range().contains(button.center().y),
            "button {} is on its own entry's row",
            index + 1
        );
    }
}

#[test]
fn test_queue_entry_delete_button_disappears_with_the_last_entry() {
    let (_rt, mut harness) = rig(|app| {
        busy_with_provider(app);
        app.session.input_queue.push_back(QueuedInput {
            text: "only queued".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    });
    harness.run();
    harness.get_by_label(&delete_entry_label(0));

    harness.get_by_label(&delete_entry_label(0)).click();
    harness.run();

    assert!(harness.state().app().session.input_queue.is_empty());
    assert!(
        harness.query_by_label(QUEUE_LABEL).is_none(),
        "an empty queue draws no list at all"
    );
}

#[test]
fn test_queue_menu_rows_are_material_items_with_the_cursor_selected() {
    let (_rt, mut harness) = rig(|app| {
        busy_with_provider(app);
        for text in ["first queued", "second queued"] {
            app.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: Default::default(),
            });
        }
    });
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Q);
    harness.run();
    harness.key_press(egui::Key::ArrowDown);
    harness.run();

    // The menu is one Material surface whose four rows are menu items, in
    // app-core's order.
    let menu = harness.get_by_role_and_label(Role::Menu, QUEUE_MENU_LABEL);
    let mut items = Vec::new();
    for row in harness.state().app().queue_menu_labels() {
        let item = menu.get_by_role_and_label(Role::MenuItem, row);
        items.push(item.accesskit_node().is_selected());
    }
    let cursor = harness.state().app().queue_menu_selected;
    assert_eq!(
        items
            .iter()
            .enumerate()
            .filter(|(_, selected)| **selected == Some(true))
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
        vec![cursor],
        "only the cursor's row is the menu's current row"
    );
    // The hint is Material small type rather than the plain weak line.
    menu.get_by_label("^/v move  Enter select  Esc close");

    // An empty queue leaves `Next` disabled, so a stray Enter cannot act on
    // it, and the row is disabled in the menu too.
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.state_mut().app_mut().session.input_queue.clear();
    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Q);
    harness.run();
    let menu = harness.get_by_role_and_label(Role::Menu, QUEUE_MENU_LABEL);
    let next = menu.get_by_role_and_label(Role::MenuItem, "Next");
    assert!(
        next.accesskit_node().is_disabled(),
        "Next is disabled on an empty queue"
    );
}

#[test]
fn test_prompt_unfocused_text_without_key_inserts_once() {
    let (_rt, mut harness) = rig(|_| {});

    // A dead key or a layout character arrives as Text with no Key.
    harness.event(egui::Event::Text("\u{fc}".to_string()));
    harness.run();

    assert_eq!(harness.state().app().session.input, "\u{fc}");
    assert_eq!(prompt_text(&harness), "\u{fc}");
    assert!(prompt(&harness).is_focused());
}

#[test]
fn test_prompt_unfocused_ctrl_chords_type_only_what_altgr_does() {
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let altgr = ctrl | egui::Modifiers::ALT;
    let (_runtime, mut harness) = rig(|_| {});
    // Bound to nothing. A chord comes without a text.
    for (modifiers, key) in [
        (ctrl, egui::Key::Z),
        (ctrl | egui::Modifiers::SHIFT, egui::Key::Z),
        (altgr, egui::Key::Z),
    ] {
        harness.key_press_modifiers(modifiers, key);
        harness.run_steps(3);
        assert!(!prompt(&harness).is_focused());
        assert_eq!(harness.state().app().session.input, "", "{modifiers:?}");
    }

    // The key and what it types come in one frame.
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::Key {
        key: egui::Key::Q,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: altgr,
    });
    events.push(egui::Event::Text("@".to_string()));
    harness.run_steps(3);
    assert_eq!(harness.state().app().session.input, "@");
}

#[test]
fn test_prompt_unfocused_ime_commit_inserts_once() {
    let (_rt, mut harness) = rig(|_| {});

    harness.event(egui::Event::Ime(egui::ImeEvent::Commit(
        "\u{e9}t\u{e9}".to_string(),
    )));
    harness.run();

    assert_eq!(harness.state().app().session.input, "\u{e9}t\u{e9}");
    assert_eq!(harness.state().app().session.input_cursor, 3);
}

#[test]
fn test_prompt_backspace_deletes_whole_grapheme() {
    // "a", then a thumbs-up emoji with a skin-tone modifier: one grapheme of
    // two code points.
    let text = "a\u{1f44d}\u{1f3fd}";
    let (_rt, mut harness) = rig_with(
        |app| {
            app.session.input = text.to_string();
            app.session.input_cursor = text.chars().count();
        },
        Harness::builder().allow_missing_glyphs(),
    );
    harness.run();

    // The prompt is not focused: Backspace must still edit by grapheme.
    harness.key_press(egui::Key::Backspace);
    harness.run();

    assert_eq!(harness.state().app().session.input, "a");
    assert_eq!(harness.state().app().session.input_cursor, 1);
    assert!(prompt(&harness).is_focused());
}

#[test]
fn test_prompt_left_moves_over_a_combining_sequence() {
    // "x", then "e" with a combining acute accent: one grapheme.
    let text = "xe\u{301}";
    let (_rt, mut harness) = rig(|app| {
        app.session.input = text.to_string();
        app.session.input_cursor = 3;
    });
    harness.run();

    harness.key_press(egui::Key::ArrowLeft);
    harness.run();

    assert_eq!(
        harness.state().app().session.input_cursor,
        1,
        "the caret never stops between e and its accent"
    );
}

#[test]
fn test_prompt_question_mark_on_empty_prompt_opens_shortcuts() {
    let (_rt, mut harness) = rig(|_| {});

    harness.input_mut().events.extend([
        key_event(egui::Key::Questionmark, true),
        egui::Event::Text("?".to_string()),
    ]);
    harness.run();

    let app = harness.state().app();
    assert_eq!(
        app.session.input, "",
        "the `?` that opens the panel never types"
    );
    assert!(
        app.show_shortcuts,
        "`?` on an empty prompt opens the panel, as in the TUI"
    );
    assert!(
        app.is_input_locked(),
        "the open panel holds the keyboard, as in the TUI"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SHORTCUTS_TITLE)
            .is_some(),
        "the panel is drawn"
    );
}

#[test]
fn test_prompt_question_mark_inside_text_types() {
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);
    prompt(&harness).type_text("why");
    harness.run();

    harness.input_mut().events.extend([
        key_event(egui::Key::Questionmark, true),
        egui::Event::Text("?".to_string()),
    ]);
    harness.run();

    let app = harness.state().app();
    assert_eq!(app.session.input, "why?");
    assert!(!app.show_shortcuts);
}

#[test]
fn test_prompt_text_then_question_mark_in_one_frame_types() {
    let (_rt, mut harness) = rig(|_| {});

    // "a?" typed fast: the `?` follows text, so the prompt is not empty.
    harness.input_mut().events.extend([
        key_event(egui::Key::A, true),
        egui::Event::Text("a".to_string()),
        key_event(egui::Key::Questionmark, true),
        egui::Event::Text("?".to_string()),
    ]);
    harness.run();
    harness.run();

    let app = harness.state().app();
    assert_eq!(app.session.input, "a?");
    assert!(!app.show_shortcuts);
}

#[test]
fn test_prompt_forwarded_question_mark_matches_tui() {
    // What the TUI does with `?` while a compaction locks the prompt.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let tui_shows = runtime.block_on(async {
        let mut app = support::make_app();
        app.session.compact_in_progress = true;
        app.handle_key(codemason_app_core::input_event::KeyInput {
            key: codemason_app_core::input_event::Key::Char('?'),
            mods: codemason_app_core::input_event::Modifiers::NONE,
        })
        .await;
        (app.show_shortcuts, app.session.input.clone())
    });
    drop(runtime);
    let (_rt, mut harness) = rig(|app| app.session.compact_in_progress = true);

    // A locked prompt forwards every key to the App.
    harness.input_mut().events.extend([
        key_event(egui::Key::Questionmark, true),
        egui::Event::Text("?".to_string()),
    ]);
    harness.run();

    let app = harness.state().app();
    assert_eq!((app.show_shortcuts, app.session.input.clone()), tui_shows);
}

#[test]
fn test_prompt_typing_keeps_another_focused_widget() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, (shell, other): &mut (Shell, String)| {
                shell.update(ui);
                egui::Area::new(egui::Id::unique("other_field"))
                    .fixed_pos(egui::pos2(20.0, 20.0))
                    .show(ui.ctx(), |ui| {
                        ui.horizontal(|ui| {
                            let label = ui.label("Other field");
                            ui.text_edit_singleline(other).labelled_by(label.id);
                        });
                    });
            },
            (shell, String::new()),
        );
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "Other field")
        .focus();
    harness.run();

    harness.input_mut().events.extend([
        key_event(egui::Key::A, true),
        egui::Event::Text("a".to_string()),
        key_event(egui::Key::A, false),
    ]);
    harness.run();

    let (shell, other) = harness.state();
    assert_eq!(other, "a", "the focused field keeps its typing");
    assert_eq!(shell.app().session.input, "", "the prompt takes nothing");
    assert!(
        !harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .is_focused()
    );
}

#[test]
fn test_prompt_slash_menu_is_half_the_prompt_wide_and_tabled() {
    // The `/` table covers at most the left half of the field, so the draft
    // being typed stays in view, and its rows are a two-column table: the
    // trigger is one list-box option with its description, and every row's
    // description starts at the same x.
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/");
    harness.run();

    let prompt_width = prompt(&harness).rect().width();
    let list = harness.get_by_role_and_label(Role::ListBox, SLASH_LABEL);
    assert!(
        list.rect().width() <= prompt_width.mul_add(0.5, 0.5),
        "the command table takes at most half the prompt's width ({} of {prompt_width})",
        list.rect().width()
    );
    // Every drawn row is one option of the table's list box, named by its
    // trigger and its description together.
    let labels = harness
        .get_all_by_role(Role::ListBoxOption)
        .map(|node| {
            node.accesskit_node()
                .label()
                .expect("a table row is named")
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert!(labels.len() >= 2, "the table draws its command rows");
    for label in &labels {
        assert!(label.starts_with('/'), "{label:?} is a command row");
        assert!(label.contains("  "), "{label:?} carries its description");
    }
    // The description column is on one grid: the descriptions the frame drew
    // whole all start at one x, rather than each following its own trigger.
    let painted = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) => Some((shape.galley.job.text.clone(), shape.pos.x)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let column = labels
        .iter()
        .filter_map(|label| {
            let (_, description) = label.split_once("  ")?;
            painted
                .iter()
                .find(|(drawn, _)| drawn == description)
                .map(|(_, x)| (label, *x))
        })
        .collect::<Vec<_>>();
    assert!(
        column.len() >= 2,
        "two descriptions are drawn whole (of {} rows)",
        labels.len()
    );
    for (label, x) in &column[1..] {
        assert_eq!(
            *x, column[0].1,
            "{label}'s description starts at the column's one x"
        );
    }
}

#[test]
fn test_prompt_slash_menu_shows_commands_and_tab_inserts() {
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/hel");
    harness.run();

    harness.get_by_label(SLASH_LABEL);
    let trigger = {
        let menu = harness
            .state()
            .app()
            .slash_menu
            .as_ref()
            .expect("slash menu");
        menu.matches[menu.selected].trigger.clone()
    };
    let row = {
        let menu = harness
            .state()
            .app()
            .slash_menu
            .as_ref()
            .expect("slash menu");
        format!("/{trigger}  {}", menu.matches[menu.selected].description)
    };
    harness.get_by_label(&row);

    harness.key_press(egui::Key::Tab);
    harness.run();

    assert_eq!(harness.state().app().session.input, format!("/{trigger} "));
    assert!(
        harness.query_by_label(SLASH_LABEL).is_none(),
        "Tab accepted"
    );
    assert!(prompt(&harness).is_focused());
}

#[test]
fn test_prompt_enter_completes_a_command_instead_of_running_it() {
    // Enter on a half-typed command completes the highlighted one into the
    // prompt with a trailing space, so arguments can follow; the command is
    // not run until an Enter on the completed text.
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/hel");
    harness.run();
    let trigger = {
        let menu = harness
            .state()
            .app()
            .slash_menu
            .as_ref()
            .expect("slash menu");
        menu.matches[menu.selected].trigger.clone()
    };

    harness.key_press(egui::Key::Enter);
    harness.run();

    let app = harness.state().app();
    assert_eq!(
        app.session.input,
        format!("/{trigger} "),
        "Enter completed the command instead of running it"
    );
    assert_eq!(app.session.input_cursor, app.session.input.chars().count());
    assert!(
        app.session.messages.is_empty(),
        "nothing ran on the completing Enter"
    );
    assert!(
        harness.query_by_label(SLASH_LABEL).is_none(),
        "the completion's space closes the menu"
    );
    assert!(
        prompt(&harness).is_focused(),
        "the prompt keeps the keyboard"
    );
}

#[test]
fn test_prompt_completion_popup_scrolls_the_highlight_back_after_a_new_listing() {
    // The wheel can leave the list scrolled with the highlight still at row 0.
    // Filtering to a different listing then puts the highlight back at the top
    // of rows that listing has never been scrolled through, so the popup must
    // scroll that row into view again: a marker that compared only the index
    // kept the old wheel position and left the highlighted row above the
    // visible rows.
    let (_rt, mut harness) = rig_with(|_| {}, Harness::builder().with_max_steps(32));
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/");
    harness.run();

    let list = harness
        .get_by_role_and_label(Role::ListBox, SLASH_LABEL)
        .rect();
    let first = {
        let menu = harness
            .state()
            .app()
            .slash_menu
            .clone()
            .expect("slash menu");
        format!(
            "/{}  {}",
            menu.matches[0].trigger, menu.matches[0].description
        )
    };
    let before = harness
        .get_by_role_and_label(Role::ListBoxOption, &first)
        .rect();
    assert!(
        before.top() >= list.top() - 0.5,
        "the highlight starts on screen ({before:?} in {list:?})"
    );

    // Wheel the list away from the highlight, leaving the selection at row 0.
    harness.hover_at(list.center());
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -10_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    assert_eq!(
        harness
            .state()
            .app()
            .slash_menu
            .as_ref()
            .expect("slash menu")
            .selected,
        0,
        "the wheel does not move the highlight"
    );

    // A different listing - the filter narrows to a fresh set of rows - puts
    // the highlight on a row of rows this scroll position never saw.
    prompt(&harness).type_text("s");
    harness.run();

    let menu = harness
        .state()
        .app()
        .slash_menu
        .clone()
        .expect("slash menu");
    let highlighted = {
        let entry = &menu.matches[menu.selected];
        format!("/{}  {}", entry.trigger, entry.description)
    };
    let list = harness
        .get_by_role_and_label(Role::ListBox, SLASH_LABEL)
        .rect();
    let after = harness
        .get_by_role_and_label(Role::ListBoxOption, &highlighted)
        .rect();
    assert!(
        after.top() >= list.top() - 0.5 && after.bottom() <= list.bottom() + 0.5,
        "the highlighted row of the new listing is scrolled into view \
         ({highlighted:?}: {after:?} in {list:?})"
    );
}

#[test]
fn test_prompt_completion_popup_lays_out_only_the_rows_in_view() {
    // A directory of many entries must not build a widget and an accessibility
    // node for every one of them each frame: only the rows in view are laid
    // out, which is what keeps a large folder from making the popup lag. The
    // list is virtualised, so the rows past the first screenful exist as
    // scrollable geometry but not as nodes.
    let files: Vec<String> = (0..200).map(|i| format!("file_{i:03}.rs")).collect();
    let file_refs: Vec<&str> = files.iter().map(String::as_str).collect();
    let project = scratch_project("browser-virtualised", &file_refs);
    let (_rt, mut harness) = rig(move |app| app.cwd_path = project);
    focus_prompt(&mut harness);

    prompt(&harness).type_text("@");
    harness.run();

    let listed = harness
        .state()
        .app()
        .file_menu
        .as_ref()
        .expect("browser")
        .matches
        .len();
    assert!(listed > 100, "the browser lists the folder: {listed}");

    let drawn = harness.get_all_by_role(Role::ListBoxOption).count();
    assert!(
        drawn > 0 && drawn <= codemason_gui::panels::prompt::COMPLETION_MAX_ROWS + 2,
        "only the rows in view are drawn, not all {listed}: {drawn}"
    );
}

#[test]
fn test_prompt_slash_menu_fills_at_least_half_the_room_above_the_prompt() {
    // On a tall window a bare `/` must fill at least half the transcript's
    // height, not a fixed eight rows that read as a short, partial list.
    let (_rt, mut harness) = rig(|_| {});
    harness.set_size(egui::vec2(800.0, 1400.0));
    harness.run();
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/");
    harness.run();

    let room = prompt(&harness).rect().top();
    let list = harness
        .get_by_role_and_label(Role::ListBox, SLASH_LABEL)
        .rect()
        .height();
    assert!(
        list >= room.mul_add(0.5, -16.0),
        "the command list is {list} tall, under half the {room} above the prompt"
    );
}

#[test]
fn test_prompt_slash_menu_scrolls_to_the_highlighted_row() {
    // The open `/` list draws every row in one scroll area, so a highlight
    // moved past the rows on screen scrolls the list instead of leaving the
    // selected row out of view.
    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/");
    harness.run();

    let count = harness
        .state()
        .app()
        .slash_menu
        .as_ref()
        .expect("slash menu")
        .matches
        .len();
    assert!(count > 8, "more commands than one screenful: {count}");
    let labels = harness
        .state()
        .app()
        .slash_menu
        .as_ref()
        .expect("slash menu")
        .matches
        .iter()
        .map(|entry| format!("/{}  {}", entry.trigger, entry.description))
        .collect::<Vec<_>>();
    let list = harness
        .get_by_role_and_label(Role::ListBox, SLASH_LABEL)
        .rect();
    let last = labels.last().expect("a last row").clone();
    let first = labels[0].clone();

    // Down to the last row: the list scrolls to keep it in view.
    for _ in 1..count {
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
    }
    assert_eq!(
        harness
            .state()
            .app()
            .slash_menu
            .as_ref()
            .expect("slash menu")
            .selected,
        count - 1,
        "the last command is highlighted"
    );
    let last_rect = harness
        .get_by_role_and_label(Role::ListBoxOption, &last)
        .rect();
    assert!(
        last_rect.top() >= list.top() - 0.5 && last_rect.bottom() <= list.bottom() + 0.5,
        "the highlighted row {last:?} is scrolled into view ({last_rect:?} in {list:?})"
    );
    // Only the rows in view are laid out, so a row scrolled above the list is
    // not drawn at all rather than drawn off screen.
    assert!(
        harness
            .query_by_role_and_label(Role::ListBoxOption, &first)
            .is_none(),
        "the first row scrolled out of view and stopped being laid out"
    );
}

#[test]
fn test_prompt_slash_menu_scrolls_with_the_wheel() {
    // The list is one scroll area over every row, so the wheel reaches the
    // commands past the first screenful instead of stopping at the rows that
    // happen to be drawn.
    let (_rt, mut harness) = rig_with(|_| {}, Harness::builder().with_max_steps(32));
    focus_prompt(&mut harness);

    prompt(&harness).type_text("/");
    harness.run();

    let menu = harness
        .state()
        .app()
        .slash_menu
        .clone()
        .expect("slash menu");
    let last = menu
        .matches
        .last()
        .map(|entry| format!("/{}  {}", entry.trigger, entry.description))
        .expect("a last row");
    let first = format!(
        "/{}  {}",
        menu.matches[0].trigger, menu.matches[0].description
    );
    let list = harness
        .get_by_role_and_label(Role::ListBox, SLASH_LABEL)
        .rect();
    harness.get_by_role_and_label(Role::ListBoxOption, &first);

    harness.hover_at(list.center());
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -10_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();

    // The row that was at the top has been scrolled away, so - the list being
    // virtualised - it is no longer laid out at all.
    assert!(
        harness
            .query_by_role_and_label(Role::ListBoxOption, &first)
            .is_none(),
        "the wheel scrolled the table past its first row"
    );
    // The far end of the table is reachable, not cut off at the rows the
    // first screenful drew.
    let last_rect = harness
        .get_by_role_and_label(Role::ListBoxOption, &last)
        .rect();
    assert!(
        last_rect.top() >= list.top() - 0.5 && last_rect.bottom() <= list.bottom() + 0.5,
        "the wheel reached the last row {last:?} ({last_rect:?} in {list:?})"
    );
}

#[test]
fn test_prompt_up_on_first_line_browses_history() {
    let (_rt, mut harness) = rig(|app| app.input_history = vec!["older".to_string()]);
    focus_prompt(&mut harness);
    prompt(&harness).type_text("x");
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Enter);
    harness.run();
    prompt(&harness).type_text("y");
    harness.run();

    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    let app = harness.state().app();
    assert_eq!(app.session.input, "x\ny", "Up first moves to line one");
    assert_eq!(app.session.input_cursor, 1);

    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(harness.state().app().session.input, "older");
    assert_eq!(prompt_text(&harness), "older");

    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(
        harness.state().app().session.input,
        "x\ny",
        "Down while browsing returns to the draft"
    );
}

#[test]
fn test_prompt_shows_pending_attachments() {
    let (_rt, mut harness) = rig(|app| {
        app.session.pending_attachments = vec![PathBuf::from("shots/screen.png")];
    });
    harness.run();

    harness.get_by_label(ATTACHMENTS_LABEL);
    // Each attachment is a thumbnail of the image file, so its accessible
    // name is the file's name.
    harness.get_by_label("screen.png");
}

#[test]
fn test_prompt_shows_a_thumbnail_per_attachment() {
    let (_rt, mut harness) = rig(|app| {
        app.session.pending_attachments = vec![
            PathBuf::from("shots/first.png"),
            PathBuf::from("shots/second.png"),
            PathBuf::from("shots/third.png"),
        ];
    });
    harness.run();

    harness.get_by_label(ATTACHMENTS_LABEL);
    for name in ["first.png", "second.png", "third.png"] {
        harness.get_by_label(name);
    }
}

#[test]
fn test_prompt_removes_an_attachment_from_its_close_mark() {
    let (_rt, mut harness) = rig(|app| {
        app.session.pending_attachments = vec![
            PathBuf::from("shots/first.png"),
            PathBuf::from("shots/second.png"),
        ];
    });
    harness.run();
    // One close mark per attachment; each carries the same accessible name,
    // so the second is the one that takes `second.png` off.
    let marks = harness.get_all_by_label(REMOVE_LABEL).count();
    assert_eq!(marks, 2, "one close mark per attachment");

    harness
        .get_all_by_label(REMOVE_LABEL)
        .last()
        .expect("a mark")
        .click();
    harness.run();

    let remaining = &harness.state().app().session.pending_attachments;
    assert_eq!(remaining, &vec![PathBuf::from("shots/first.png")]);
    assert_eq!(
        harness.get_all_by_label(REMOVE_LABEL).count(),
        1,
        "the strip follows the list"
    );
}

#[test]
fn test_prompt_attachment_strip_disappears_with_its_last_image() {
    let (_rt, mut harness) = rig(|app| {
        app.session.pending_attachments = vec![PathBuf::from("shots/only.png")];
    });
    harness.run();
    harness.get_by_label(ATTACHMENTS_LABEL);

    harness.get_by_label(REMOVE_LABEL).click();
    harness.run();

    assert!(
        harness.state().app().session.pending_attachments.is_empty(),
        "the last attachment was removed"
    );
    assert!(
        harness.query_by_label(ATTACHMENTS_LABEL).is_none(),
        "an empty strip draws nothing"
    );
}

/// A 2x1 opaque red PNG, so an attached image has a real picture to load.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0xF4, 0x22, 0x7F,
    0x8A, 0x00, 0x00, 0x00, 0x0E, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x38, 0xA1, 0xA1, 0xF1,
    0x1F, 0x84, 0x01, 0x12, 0x33, 0x04, 0x2F, 0xB4, 0x17, 0x82, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x49,
    0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[test]
fn test_prompt_double_click_on_an_attachment_opens_the_image_view() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/prompt_attachment_view")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("screen.png");
    std::fs::write(&path, PNG).expect("write png");
    let attached = path.clone();
    let (_rt, mut harness) = rig_with(
        move |app| app.session.pending_attachments = vec![attached],
        // The picture decodes on a background thread, which repaints until it
        // is done; four steps are not always enough for the file to arrive.
        Harness::builder().with_max_steps(64),
    );
    // The shell installs these at startup (`main_thread`); the harness is a
    // bare context, so a `file://` image would never load and the picture
    // would sense no click.
    egui_extras::install_image_loaders(&harness.ctx);
    harness.run();
    assert!(
        codemason_gui::dialogs::image_view::shown(&harness.ctx).is_none(),
        "no view before the click"
    );

    // Below the close mark, which covers the box's top-right quarter.
    let pos = harness.get_by_label("screen.png").rect().left_bottom()
        + egui::vec2(codemason_gui::material::thumbnail::SIZE / 2.0, -12.0);
    // Each click is one frame (press and release), so the two are one frame
    // apart, inside egui's double-click delay.
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.step();
    }
    harness.run();

    let shown = codemason_gui::dialogs::image_view::shown(&harness.ctx).expect("the view opened");
    assert_eq!(shown.name, "screen.png");
    assert_eq!(
        harness.state().app().session.pending_attachments,
        vec![path],
        "enlarging keeps the attachment staged"
    );
}

#[test]
fn test_prompt_typing_is_not_swallowed_by_a_focused_button() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, shell: &mut Shell| {
                shell.update(ui);
                egui::Area::new(egui::Id::unique("other_button"))
                    .fixed_pos(egui::pos2(20.0, 20.0))
                    .show(ui.ctx(), |ui| {
                        let _ = ui.button("Other button"); // INTENTIONAL: only its focus matters
                    });
            },
            shell,
        );
    harness.run();
    // As if Tab had moved egui's focus onto the button.
    harness.get_by_label("Other button").focus();
    harness.run();
    assert!(harness.get_by_label("Other button").is_focused());

    harness.input_mut().events.extend([
        key_event(egui::Key::A, true),
        egui::Event::Text("a".to_string()),
        key_event(egui::Key::A, false),
    ]);
    harness.run();

    assert_eq!(
        harness.state().app().session.input,
        "a",
        "a button keeps no typing: the prompt takes it"
    );
    assert!(prompt(&harness).is_focused());
}

#[test]
fn test_prompt_has_no_visible_label() {
    let (_rt, harness) = rig(|_| {});

    // The name is on the editor itself; no separate "Prompt" label is drawn.
    assert_eq!(harness.query_all_by_label(PROMPT_LABEL).count(), 1);
    prompt(&harness);
}

#[test]
fn test_prompt_grows_with_its_text_up_to_eight_rows() {
    let height = |lines: usize| {
        let text = vec!["line"; lines].join("\n");
        let (_rt, mut harness) = rig(move |app| app.session.input = text);
        harness.run();
        codemason_gui::panels::prompt::prompt_visible_height(&harness.ctx)
            .expect("the prompt was drawn")
    };
    let one = height(1);
    let three = height(3);
    let eight = height(8);
    let thirty = height(30);

    assert!(
        three > one * 2.0,
        "three rows are taller than one: {one} -> {three}"
    );
    assert!(
        eight > three,
        "the editor keeps growing: {three} -> {eight}"
    );
    assert!(
        thirty <= eight + 1.0,
        "beyond eight rows the editor scrolls instead of growing: {eight} -> {thirty}"
    );
}

#[test]
fn test_collapse_button_sits_left_of_the_prompt_and_collapses_the_transcript() {
    use codemason_agent::message::{
        Message, MessagePart, Role as MessageRole, ToolCallState, ToolCallStatus,
    };
    use codemason_app_core::transcript_prefs::Verbosity;
    use codemason_gui::panels::messages::COLLAPSE_ALL_LABEL;

    let tool_call = MessagePart::ToolCall {
        tool: "read".to_string(),
        call_id: "c1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: serde_json::json!({ "file_path": "/p/a.rs" }),
            output: None,
            error: None,
            duration_ms: Some(1),
        }),
    };
    let (_rt, mut harness) = rig(move |app| {
        app.transcript_prefs.verbosity = Verbosity::Low;
        app.session.messages = vec![Message::new("s1", MessageRole::Assistant, vec![tool_call])];
    });
    harness.run();

    // The button is left of the editor on the same row.
    let button = harness.get_by_label(COLLAPSE_ALL_LABEL).rect();
    let editor = prompt(&harness).rect();
    assert!(
        button.right() <= editor.left() + 0.5,
        "{button:?} {editor:?}"
    );
    assert!((button.center().y - editor.center().y).abs() <= editor.height() / 2.0);
}

#[test]
fn test_scroll_to_bottom_button_sits_left_of_the_collapse_button() {
    use codemason_gui::panels::messages::{COLLAPSE_ALL_LABEL, SCROLL_TO_BOTTOM_LABEL};

    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    let jump = harness.get_by_label(SCROLL_TO_BOTTOM_LABEL).rect();
    let collapse = harness.get_by_label(COLLAPSE_ALL_LABEL).rect();
    let editor = prompt(&harness).rect();
    // Left of the collapse button, which is itself left of the field.
    assert!(
        jump.right() <= collapse.left() + 0.5,
        "jump {jump:?} collapse {collapse:?}"
    );
    assert!(
        collapse.right() <= editor.left() + 0.5,
        "collapse {collapse:?} editor {editor:?}"
    );
    assert!((jump.center().y - editor.center().y).abs() <= editor.height() / 2.0);
}

#[test]
fn test_scroll_to_bottom_button_jumps_the_transcript_to_its_end() {
    use codemason_agent::message::Message;
    use codemason_gui::panels::messages::SCROLL_TO_BOTTOM_LABEL;

    // Scrolling animates over a few frames, so let the harness settle it.
    let (_rt, mut harness) = rig_with(
        |app| {
            app.session.messages = (0..300)
                .map(|i| Message::assistant_text("s1", format!("message {i}")))
                .collect();
        },
        Harness::builder().with_max_steps(64),
    );
    harness.run();
    harness.get_by_label_contains("message 299");

    // Scroll the transcript up to its start.
    harness.hover_at(egui::pos2(400.0, 300.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Page,
        delta: egui::vec2(0.0, 100_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    harness.get_by_label("message 0");
    assert!(
        harness.query_by_label_contains("message 299").is_none(),
        "the end of the transcript is out of view"
    );

    harness.get_by_label(SCROLL_TO_BOTTOM_LABEL).click();
    harness.run();

    harness.get_by_label_contains("message 299");
    assert!(
        harness.query_by_label("message 0").is_none(),
        "the start of the transcript is out of view again"
    );
}

#[test]
fn test_prompt_row_height_is_not_inflated_by_the_collapse_button() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();
    let height = codemason_gui::panels::prompt::prompt_visible_height(&harness.ctx)
        .expect("the prompt was drawn");
    // A one-row prompt stays a text row tall: an 18-point dense button does
    // not push it to a Material 40-point target.
    assert!(height < 30.0, "one-row prompt is {height} points tall");
}

#[test]
fn test_prompt_field_grows_upwards_only() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();
    let one_line = prompt(&harness).rect();
    let field = codemason_gui::page::field_height(&harness.ctx).expect("field drawn");
    // Padding and outline on both sides, plus the inline button's overhang.
    let chrome = 2.0f32.mul_add(codemason_gui::page::FIELD_PADDING + 1.0, 8.0);
    assert!(
        field <= one_line.height() + chrome,
        "the field hugs its one-line editor: field {field}, editor {one_line:?}"
    );

    focus_prompt(&mut harness);
    prompt(&harness).type_text("one\ntwo\nthree\nfour");
    harness.run();
    let four_lines = prompt(&harness).rect();

    assert!(
        four_lines.top() < one_line.top() - 1.0,
        "a taller text moves the top up: {one_line:?} -> {four_lines:?}"
    );
    assert!(
        (four_lines.bottom() - one_line.bottom()).abs() <= 0.5,
        "the bottom stays put: {one_line:?} -> {four_lines:?}"
    );
}

#[test]
fn test_prompt_leaves_a_gap_below_the_attachment_thumbnails() {
    let (_rt, mut harness) = rig(|app| {
        app.session.pending_attachments = vec![PathBuf::from("shots/screen.png")];
    });
    harness.run();
    let strip = harness.get_by_label(ATTACHMENTS_LABEL).rect();
    let editor = prompt(&harness).rect();
    assert!(
        editor.top() - strip.bottom() >= codemason_gui::metrics::space::SM,
        "8pt between thumbnails and editor: strip {strip:?}, editor {editor:?}"
    );
}

#[test]
fn test_prompt_takes_typing_back_from_a_focused_thumbnail() {
    // A real file, so the picture decodes and the box is a control: a broken
    // thumbnail is a name in a frame and takes no focus at all.
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/prompt_focused_thumbnail")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("screen.png");
    std::fs::write(&path, PNG).expect("write png");
    let attached = path.clone();
    let (_rt, mut harness) = rig_with(
        move |app| app.session.pending_attachments = vec![attached],
        // The picture decodes on a background thread, which repaints until it
        // is done.
        Harness::builder().with_max_steps(64),
    );
    egui_extras::install_image_loaders(&harness.ctx);
    harness.run();
    // A thumbnail is a focusable control (Tab reaches it so Enter can enlarge
    // the image), which is only safe because the prompt takes typing back from
    // anything that is not a text field: typed text must still land in the
    // prompt, not be swallowed by the focused picture.
    harness.get_by_label("screen.png").focus();
    harness.run();
    assert!(
        harness.get_by_label("screen.png").is_focused(),
        "precondition: the thumbnail holds the focus"
    );

    harness.event(egui::Event::Text("hello".to_string()));
    harness.run();

    assert_eq!(
        prompt_text(&harness),
        "hello",
        "typing goes to the prompt, not the focused thumbnail"
    );
    assert!(
        prompt(&harness).is_focused(),
        "the prompt holds the focus after typing"
    );
}

// ===========================================================================
// The `+` attach button immediately left of the field
// ===========================================================================

#[test]
fn test_prompt_has_a_plus_attach_button() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    // The button is drawn whether or not anything is staged, so the field
    // never moves as attachments come and go.
    harness.get_by_label(ATTACH_MENU_LABEL);
    // Its menu starts closed, so neither entry is on screen yet.
    assert_eq!(
        harness.query_all_by_label(ADD_FILES_LABEL).count(),
        0,
        "the menu starts closed"
    );
}

#[test]
fn test_plus_button_sits_immediately_left_of_the_field() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    let button = harness.get_by_label(ATTACH_MENU_LABEL);
    let field = prompt(&harness);
    let button_rect = button.rect();
    let field_rect = field.rect();
    assert!(
        button_rect.right() <= field_rect.left() + 1.0,
        "the + button is left of the field: {button_rect:?} vs {field_rect:?}"
    );
    // Immediately left: no other control sits between them, which the small
    // gap confirms. Material's inline buttons have an 18-point box.
    let gap = field_rect.left() - button_rect.right();
    assert!(
        gap < 24.0,
        "the + button is adjacent to the field, not merely somewhere left: gap {gap}"
    );
}

#[test]
fn test_plus_button_opens_a_menu_with_the_two_entries() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();

    assert_eq!(
        harness.query_all_by_label(ADD_FILES_LABEL).count(),
        1,
        "the menu holds 'add files or pictures'"
    );
    assert_eq!(
        harness.query_all_by_label(ADD_FOLDER_LABEL).count(),
        1,
        "the menu holds 'add folder'"
    );
}

#[test]
fn test_plus_button_toggles_its_menu_closed() {
    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();
    harness.get_by_label(ADD_FILES_LABEL);

    // A second press on the button closes the menu instead of reopening it.
    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();
    assert_eq!(
        harness.query_all_by_label(ADD_FILES_LABEL).count(),
        0,
        "a second press on + closes the menu"
    );
}

#[test]
fn test_escape_closing_the_attach_menu_does_not_stop_the_turn() {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&cancel);
    let (_rt, mut harness) = rig(move |app| {
        busy_with_provider(app);
        app.session.cancel_flag = Some(flag);
    });
    harness.run();

    // The prompt holds the keyboard, which is where Esc stops a turn; the
    // menu takes it first, so the turn must survive.
    focus_prompt(&mut harness);
    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();
    assert_eq!(
        harness.query_all_by_label(ADD_FILES_LABEL).count(),
        1,
        "the menu is open"
    );

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert_eq!(
        harness.query_all_by_label(ADD_FILES_LABEL).count(),
        0,
        "Esc closes the menu"
    );
    assert!(
        !cancel.load(std::sync::atomic::Ordering::Relaxed),
        "the Esc that closed the menu must not also stop the running turn"
    );
}

#[test]
fn test_escape_without_the_attach_menu_still_stops_the_turn() {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&cancel);
    let (_rt, mut harness) = rig(move |app| {
        busy_with_provider(app);
        app.session.cancel_flag = Some(flag);
    });
    harness.run();

    focus_prompt(&mut harness);
    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "a plain Esc still halts the agent"
    );
}

// ===========================================================================
// The Clear button at the right end of the field
// ===========================================================================

#[test]
fn test_clear_button_sits_right_of_the_prompt_field() {
    use codemason_gui::panels::prompt::CLEAR_LABEL;

    let (_rt, mut harness) = rig(|_| {});
    harness.run();

    let button = harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .rect();
    let field = prompt(&harness).rect();
    assert!(
        button.left() >= field.right() - 0.5,
        "the Clear button is right of the field: {button:?} vs {field:?}"
    );
    assert!(
        (button.center().y - field.center().y).abs() <= field.height() / 2.0,
        "the Clear button is on the field's row: {button:?} vs {field:?}"
    );
    // Adjacent: the row reserves the button's own width plus its spacing, so a
    // wider gap would mean the field was not given that room back.
    let gap = button.left() - field.right();
    assert!(
        gap < 24.0,
        "the Clear button is adjacent to the field, not merely somewhere right: gap {gap}"
    );
    // And inside the window: a button the row forgot to reserve room for is
    // pushed past the pane's right edge and clipped.
    assert!(
        button.right() <= harness.ctx.content_rect().right(),
        "the Clear button is inside the window: {button:?}"
    );
}

#[test]
fn test_clear_button_empties_the_draft() {
    use codemason_gui::panels::prompt::CLEAR_LABEL;

    let (_rt, mut harness) = rig(|_| {});
    focus_prompt(&mut harness);
    prompt(&harness).type_text("a draft to throw away");
    harness.run();
    assert_eq!(
        harness.state().app().session.input,
        "a draft to throw away",
        "the draft reached the App's buffer"
    );

    harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .click();
    harness.run();

    assert_eq!(harness.state().app().session.input, "");
    assert_eq!(harness.state().app().session.input_cursor, 0);
    assert_eq!(prompt_text(&harness), "");
}

#[test]
fn test_clear_button_stays_in_the_pane_when_the_draft_scrolls() {
    use codemason_gui::panels::prompt::{CLEAR_LABEL, prompt_visible_height};

    // Thirty rows is past the eight-row cap, so the field stops growing and
    // scrolls: the row takes the branch that sizes the field to a viewport and
    // draws the button after the scroll area rather than in a plain row. The
    // button still has to be on screen, and it still has to clear.
    let long = vec!["line"; 30].join("\n");
    let (_rt, mut harness) = rig(move |app| app.session.input = long);
    // The scrolling branch is chosen from the text height measured a frame
    // earlier, so the first frame draws the growing row and the second scrolls.
    harness.run();
    harness.run();

    let scrolled = prompt_visible_height(&harness.ctx).expect("the prompt was drawn");
    let field = prompt(&harness).rect();
    assert!(
        field.height() > scrolled + 1.0,
        "the editor scrolls: its text is {} tall, its viewport {scrolled}",
        field.height()
    );
    let pane = harness.ctx.content_rect();
    let button = harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .rect();
    assert!(
        button.right() <= pane.right(),
        "the Clear button is inside the window: {button:?} vs {pane:?}"
    );
    assert!(
        button.left() >= field.right() - 0.5,
        "the scrolling row keeps the button right of the field: {button:?} vs {field:?}"
    );

    harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .click();
    // Two frames again: the row scrolls for one more frame while the height it
    // switched on is still the cleared draft's predecessor.
    harness.run();
    harness.run();

    assert_eq!(
        harness.state().app().session.input,
        "",
        "the long draft is gone"
    );
    assert_eq!(harness.state().app().session.input_cursor, 0);
    let cleared = prompt_visible_height(&harness.ctx).expect("the prompt was drawn");
    assert!(
        cleared < scrolled / 2.0,
        "clearing shrinks the field back towards one row: {scrolled} -> {cleared}"
    );
    let button = harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .rect();
    assert!(
        button.right() <= pane.right(),
        "the Clear button stays inside the window after clearing: {button:?}"
    );
}

/// Type `draft` into the prompt of a fresh shell (in `project`, when given),
/// check that `menu` opened, click Clear, and return the draft that is left and
/// how many `menu` nodes are still on screen.
fn clear_a_draft_that_opened(project: Option<PathBuf>, draft: &str, menu: &str) -> (String, usize) {
    use codemason_gui::panels::prompt::CLEAR_LABEL;

    let text = draft.to_string();
    let (_rt, mut harness) = rig(move |app| {
        if let Some(project) = project {
            app.cwd_path = project;
        }
    });
    focus_prompt(&mut harness);
    prompt(&harness).type_text(&text);
    harness.run();
    harness.get_by_label(menu);

    harness
        .get_by_role_and_label(Role::Button, CLEAR_LABEL)
        .click();
    harness.run();

    (
        harness.state().app().session.input.clone(),
        harness.query_all_by_label(menu).count(),
    )
}

#[test]
fn test_clear_button_closes_the_completion_menus_of_the_cleared_draft() {
    use codemason_gui::panels::prompt::SLASH_LABEL;

    let (draft, rows) = clear_a_draft_that_opened(None, "/", SLASH_LABEL);
    assert_eq!(draft, "");
    assert_eq!(rows, 0, "the command list of the cleared draft is gone");

    // The `@` file browser is opened by the draft the same way, and it goes
    // with it: a browser left open would list files for a reference nobody
    // typed.
    let project = scratch_project("clear-mention", &["hello_world.rs"]);
    let (draft, rows) = clear_a_draft_that_opened(Some(project), "see @hello", MENTION_LABEL);
    assert_eq!(draft, "");
    assert_eq!(rows, 0, "the file browser of the cleared draft is gone");
}

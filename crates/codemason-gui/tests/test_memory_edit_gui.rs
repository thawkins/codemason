//! Tests for the Memory pane's editor (`codemason_gui::dialogs::memory_edit`):
//! the memory's own content is what it shows, an edit is what Save stores, and
//! an edit at risk is never thrown away by a stray Esc or a click on the close
//! button.
//!
//! The dialog is GUI state in egui memory, so each test builds a harness whose
//! state is the App (the dialog saves through it) and opens the editor on a
//! stored memory, then drives it the way the window does: by clicking its
//! buttons and typing into its area.

#[path = "support/mod.rs"]
mod support;
#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::app::App;
use codemason_gui::Shell;
use codemason_gui::dialogs::memory_edit::{
    self, CANCEL, CLOSE, CONTENT_LABEL, DISCARD, DISCARD_QUESTION, KEEP_EDITING, SAVE, TITLE,
};
use codemason_gui::dialogs::overlay_open;
use codemason_gui::panels::memory::{EDIT, memory_ui};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// Store one memory of `category` for the app's project and return its id.
fn remember(app: &App, content: &str, category: &str) -> i64 {
    let project = app.cwd_path.to_string_lossy().to_string();
    let project_id = app.storage.memory_scope(&app.cwd_path).project_id;
    app.storage
        .create_memory(
            content,
            category,
            "test",
            0.9,
            &project,
            &project_id,
            "",
            &[],
        )
        .expect("store memory")
}

/// The content the memory `id` holds now.
fn stored(app: &App, id: i64) -> String {
    app.storage
        .get_memory(id)
        .expect("read the memory")
        .expect("the memory is still there")
        .content
}

/// The summary line the Memory pane hands the editor.
fn summary(id: i64) -> String {
    format!("Fact memory #{id}")
}

/// A harness drawing the editor over `app`, with `memory` open in it.
fn editor(app: App, memory: i64, content: &str) -> Harness<'static, App> {
    let line = summary(memory);
    let content = content.to_string();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(820.0, 760.0))
        .build_ui_state(
            move |ui, app: &mut App| {
                memory_edit::show(ui.ctx(), app);
            },
            app,
        );
    memory_edit::open(&harness.ctx, memory, &line, &content);
    harness.run();
    harness
}

/// Type `text` into the content area, after a click that puts the caret in it.
fn type_into_area(harness: &mut Harness<'static, App>, text: &str) {
    harness.get_by_label(CONTENT_LABEL).click();
    harness.get_by_label(CONTENT_LABEL).type_text(text);
    harness.run();
}

/// The editor's draft, as the area shows it.
fn draft(harness: &Harness<'static, App>) -> String {
    harness
        .get_by_label(CONTENT_LABEL)
        .value()
        .expect("the area shows its draft")
}

#[test]
fn test_memory_editor_shows_the_memorys_content_and_stores_an_edit() {
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");

    assert!(memory_edit::is_open(&harness.ctx));
    // The dialog and its headline both carry the title.
    assert!(harness.query_all_by_label(TITLE).next().is_some());
    // The line under the headline names the memory the pane asked about.
    assert!(harness.query_all_by_label(&summary(id)).next().is_some());
    assert_eq!(
        draft(&harness),
        "uses nextest for tests",
        "the area starts on the memory's own content"
    );
    // Nothing has changed, so there is nothing to store.
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "Save is disabled while the draft is the memory's own text"
    );

    type_into_area(&mut harness, " and never cargo test");
    let typed = draft(&harness);
    assert_ne!(
        typed, "uses nextest for tests",
        "the edit reaches the draft"
    );
    assert!(
        typed.contains("and never cargo test"),
        "the typed text is in the draft: {typed}"
    );
    assert!(
        !harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "an edit can be stored"
    );

    harness.get_by_label(SAVE).click();
    harness.run();

    assert!(
        !memory_edit::is_open(&harness.ctx),
        "Save closes the editor"
    );
    assert_eq!(
        stored(harness.state(), id),
        typed,
        "the memory holds exactly what the editor showed"
    );
    assert!(
        harness.state().memory_cache_dirty,
        "the pane re-reads its rows so the card shows the new text"
    );
}

#[test]
fn test_memory_editor_cancel_closes_without_storing() {
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");

    type_into_area(&mut harness, " (and more)");
    harness.get_by_label(CANCEL).click();
    harness.run();

    assert!(!memory_edit::is_open(&harness.ctx), "Cancel closes at once");
    assert_eq!(
        stored(harness.state(), id),
        "uses nextest for tests",
        "Cancel stores nothing"
    );
}

#[test]
fn test_memory_editor_escape_on_an_untouched_memory_closes_at_once() {
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        !memory_edit::is_open(&harness.ctx),
        "nothing would be lost, so Esc closes"
    );
    assert!(
        harness
            .query_all_by_label(DISCARD_QUESTION)
            .next()
            .is_none(),
        "an untouched memory is not asked about"
    );
}

#[test]
fn test_memory_editor_escape_asks_before_it_loses_an_edit() {
    // Esc on an edited draft asks first, and Keep editing brings the draft back
    // whole - so the answer is a real choice, not a warning before the loss.
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");
    type_into_area(&mut harness, " (and more)");
    let typed = draft(&harness);

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        memory_edit::is_open(&harness.ctx),
        "the question keeps it open"
    );
    assert!(
        harness
            .query_all_by_label(DISCARD_QUESTION)
            .next()
            .is_some(),
        "the question replaces the editor"
    );
    assert!(
        harness.query_all_by_label(CONTENT_LABEL).next().is_none(),
        "the area is not drawn behind the question"
    );
    assert_eq!(
        stored(harness.state(), id),
        "uses nextest for tests",
        "asking stores nothing"
    );

    harness.get_by_label(KEEP_EDITING).click();
    harness.run();

    assert_eq!(
        draft(&harness),
        typed,
        "Keep editing brings the draft back whole"
    );
    // And the draft it brought back is the one Save stores.
    harness.get_by_label(SAVE).click();
    harness.run();
    assert_eq!(stored(harness.state(), id), typed);
}

#[test]
fn test_memory_editor_close_button_asks_before_it_discards() {
    // The headline's close ("X") is a second way out, and it asks the same
    // question: only Discard loses the edit.
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");
    type_into_area(&mut harness, " (and more)");

    harness.get_by_label(CLOSE).click();
    harness.run();

    assert!(memory_edit::is_open(&harness.ctx));
    assert!(
        harness
            .query_all_by_label(DISCARD_QUESTION)
            .next()
            .is_some()
    );

    harness.get_by_label(DISCARD).click();
    harness.run();

    assert!(
        !memory_edit::is_open(&harness.ctx),
        "Discard closes the editor"
    );
    assert_eq!(
        stored(harness.state(), id),
        "uses nextest for tests",
        "Discard loses the edit and stores nothing"
    );
}

#[test]
fn test_memory_editor_reports_a_memory_that_is_gone() {
    // A memory forgotten elsewhere while the editor is open: the save reports
    // it in the dialog rather than closing on a write that did not happen.
    let app = support::make_app();
    let id = remember(&app, "uses nextest for tests", "fact");
    let mut harness = editor(app, id, "uses nextest for tests");

    harness
        .state_mut()
        .storage
        .delete_memory(id)
        .expect("forget the memory");
    type_into_area(&mut harness, " (and more)");
    harness.get_by_label(SAVE).click();
    harness.run();

    assert!(
        memory_edit::is_open(&harness.ctx),
        "a refused save keeps the draft"
    );
    let message = format!("Memory #{id} no longer exists");
    assert!(
        harness.query_all_by_label(&message).next().is_some(),
        "the dialog says why it did not save"
    );
    assert!(
        harness.query_all_by_label(CONTENT_LABEL).next().is_some(),
        "the draft is still there to copy out"
    );
}

/// A harness drawing the Memory pane and then the editor over `app`, in the
/// order the window draws them: the pane opens the editor, and the editor is
/// what the reader sees on top of it.
fn pane_and_editor(app: App) -> Harness<'static, App> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(820.0, 760.0))
        .build_ui_state(
            move |ui, app: &mut App| {
                memory_ui(ui, app, &palette);
                memory_edit::show(ui.ctx(), app);
            },
            app,
        );
    harness.run();
    harness
}

/// Right-click on `pos`: press the secondary button, then release it a frame
/// later, as the pane's own card-menu tests do.
fn right_click(harness: &mut Harness<'static, App>, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.run();
    harness.input_mut().events.push(button(true));
    harness.step();
    harness.input_mut().events.push(button(false));
    harness.run();
}

#[test]
fn test_memory_card_menu_edit_opens_that_card() {
    // The pane's card menu offers Edit beside Delete, and Edit opens the memory
    // the card draws - the card the pointer is on, not the cursor's row.
    let app = support::make_app();
    remember(&app, "uses nextest for tests", "fact");
    remember(&app, "prefers tabs", "preference");
    let mut harness = pane_and_editor(app);

    // One category per card, so the `fact` memory is the first card and the
    // cursor starts on it; the menu is opened on the `preference` card below.
    let card = harness.get_by_label_contains("prefers tabs").rect();
    right_click(&mut harness, card.center());
    harness.get_by_role_and_label(Role::MenuItem, EDIT).click();
    harness.run();

    assert!(memory_edit::is_open(&harness.ctx), "Edit opens the editor");
    assert_eq!(
        draft(&harness),
        "prefers tabs",
        "the editor holds the memory the menu was opened on"
    );
}

/// Press `key` with `modifiers` in `harness`, and run the frame that reads it.
fn press(harness: &mut Harness<'static, Shell>, key: egui::Key, modifiers: egui::Modifiers) {
    for pressed in [true, false] {
        harness.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
        harness.run();
    }
}

#[test]
fn test_memory_editor_holds_the_windows_keys() {
    // The editor is not one of app-core's modals, so it is the shell that
    // decides the window's keys stay with it: while it is up no key reaches the
    // App. Alt+M is the Memory pane's own toggle, so a key that leaked through
    // would hide the pane the editor was opened from.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.show_memory = true;
    let id = remember(&app, "uses nextest for tests", "fact");
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(16);
    let shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();

    memory_edit::open(&harness.ctx, id, &summary(id), "uses nextest for tests");
    harness.run();
    assert!(
        harness.query_all_by_label(TITLE).next().is_some(),
        "the window draws the editor"
    );
    assert!(
        overlay_open(&harness.ctx),
        "the editor is one of the overlays that hold the keys"
    );

    press(&mut harness, egui::Key::M, egui::Modifiers::ALT);

    assert!(
        harness.state().app().show_memory,
        "a key reached the App behind the editor and hid the pane"
    );
    assert!(
        memory_edit::is_open(&harness.ctx),
        "the editor is still open after a key that was not its own"
    );
}

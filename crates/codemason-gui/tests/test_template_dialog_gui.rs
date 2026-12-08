//! Tests for the Template dialog (`codemason_gui::dialogs::template`): the
//! Insert tab's Template opens it, Apply fills the prompt with the rendered
//! template through `App::apply_template`, a blank list cannot be applied, and
//! Cancel or Esc closes it changing nothing.
//!
//! The templates are written into a `target/temp` scratch directory (never the
//! repository), and the App's working directory points at it, so the dialog
//! reads only what the test wrote.

use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::template::{APPLY, ARGUMENTS_LABEL, CANCEL, TEMPLATE_TITLE, is_open};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

#[path = "support/mod.rs"]
mod support;

/// A scratch directory holding one project template.
///
/// The directory and its removal on drop are [`support::Scratch`]'s; only the
/// template layout is this test's own.
struct Scratch {
    dir: support::Scratch,
}

impl Scratch {
    /// A project with one `greet` template.
    ///
    /// # Arguments
    ///
    /// * `name` - a label for the caller's readability. Each instance gets its
    ///   own directory, so two tests never share one whatever it is called.
    fn new(name: &str) -> Self {
        let _ = name;
        let dir = support::Scratch::new();
        let templates = dir.dir().join(".codemason/templates");
        std::fs::create_dir_all(&templates).expect("template dir");
        // A template's body is the file's whole content; `{{arguments}}` is
        // replaced by the dialog's arguments field.
        std::fs::write(templates.join("greet.md"), "Hello {{arguments}}!\n")
            .expect("template file");
        Self { dir }
    }
}

/// A running window whose App works in `dir`, with the Template dialog opened
/// from the Insert tab. The runtime is returned so it outlives the harness.
fn opened(dir: &std::path::Path) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.cwd_path = dir.to_path_buf();
    app.session.directory = dir.to_path_buf();
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("Insert").click();
    harness.run();
    harness.get_by_label("Template").click();
    harness.run();
    (runtime, harness)
}

#[test]
fn test_template_dialog_opens_from_the_insert_tab() {
    let scratch = Scratch::new("opens");
    let (_runtime, harness) = opened(scratch.dir.dir());
    assert!(is_open(&harness.ctx));
    assert!(harness.query_all_by_label(TEMPLATE_TITLE).next().is_some());
    assert!(
        harness.query_all_by_label("greet").next().is_some(),
        "the project template is listed"
    );
}

#[test]
fn test_template_dialog_apply_fills_the_prompt() {
    let scratch = Scratch::new("apply");
    let (_runtime, mut harness) = opened(scratch.dir.dir());
    harness.get_by_label(ARGUMENTS_LABEL).type_text("world");
    harness.run();
    harness.get_by_label("greet").click();
    harness.run();
    harness.get_by_label(APPLY).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    let app = harness.state().app();
    assert_eq!(
        app.session.input, "Hello world!\n",
        "the rendered template is in the prompt"
    );
    assert_eq!(
        app.session.input_cursor,
        app.session.input.chars().count(),
        "the cursor sits at the end of the filled prompt"
    );
}

#[test]
fn test_template_dialog_cancel_changes_nothing() {
    let scratch = Scratch::new("cancel");
    let (_runtime, mut harness) = opened(scratch.dir.dir());
    harness.get_by_label("greet").click();
    harness.run();
    harness.get_by_label(CANCEL).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(
        harness.state().app().session.input.is_empty(),
        "Cancel applies nothing"
    );
}

#[test]
fn test_template_dialog_esc_closes_without_applying() {
    let scratch = Scratch::new("esc");
    let (_runtime, mut harness) = opened(scratch.dir.dir());
    harness.get_by_label("greet").click();
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(
        harness.state().app().session.input.is_empty(),
        "Esc applies nothing"
    );
}

#[test]
fn test_template_dialog_yields_to_the_quit_confirmation() {
    // Deep-refactor audit 2026-12-05, GU-01: the Template dialog was outside
    // both overlay gates, so it was drawn over the quit confirmation and took
    // its Esc. Now it is hidden while the question is asked, untouched.
    let scratch = Scratch::new("quit");
    let (_runtime, mut harness) = opened(scratch.dir.dir());
    harness.state_mut().app_mut().request_quit();
    harness.run();
    assert!(
        harness.query_all_by_label("greet").next().is_none(),
        "the Template dialog is not drawn over the quit confirmation"
    );
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(
        !harness.state().app().quit_confirm_open,
        "Esc answers the quit confirmation"
    );
    assert!(is_open(&harness.ctx), "the Template dialog comes back");
}

#[test]
fn test_template_dialog_counts_as_an_overlay() {
    // GU-06: one predicate serves the key router and the native-menu gate,
    // so every overlay dialog, the Template dialog included, is in it.
    let scratch = Scratch::new("overlay");
    let (_runtime, harness) = opened(scratch.dir.dir());
    assert!(codemason_gui::dialogs::overlay_open(&harness.ctx));
    let ctx = egui::Context::default();
    assert!(!codemason_gui::dialogs::overlay_open(&ctx));
    for open in [
        codemason_gui::dialogs::about::open,
        codemason_gui::dialogs::swarm::open,
        codemason_gui::dialogs::diff_view::open,
    ] {
        let ctx = egui::Context::default();
        open(&ctx);
        assert!(codemason_gui::dialogs::overlay_open(&ctx));
    }
    // The Create dialogs read what they offer from the app, so they open from
    // one; each is still an overlay the key router and the menu gate see.
    let ctx = egui::Context::default();
    codemason_gui::dialogs::spec_create::open(&ctx, harness.state().app());
    assert!(codemason_gui::dialogs::overlay_open(&ctx));
}

#[test]
fn test_template_dialog_reads_the_templates_once_on_open() {
    // GU-03: the dialog re-read every template file on every frame. It now
    // reads them when it opens, so a frame after the file is gone still shows
    // and applies what it read; reopening reads again. The template's name is
    // this test's own, so a personal template (`~/.codemason/templates`) of
    // the same name cannot stand in for it.
    const NAME: &str = "gu03-read-once-probe";
    let scratch = Scratch::new("read-once");
    let file = scratch
        .dir
        .dir()
        .join(".codemason/templates")
        .join(format!("{NAME}.md"));
    std::fs::write(&file, "Read once {{arguments}}\n").expect("template file");
    let (_runtime, mut harness) = opened(scratch.dir.dir());
    std::fs::remove_file(&file).expect("remove the template");
    harness.run();
    harness.get_by_label(NAME).click();
    harness.run();
    harness.get_by_label(APPLY).click();
    harness.run();
    assert_eq!(
        harness.state().app().session.input,
        "Read once \n",
        "the template read on open is applied"
    );

    harness.get_by_label("Template").click();
    harness.run();
    assert!(is_open(&harness.ctx), "the dialog reopens");
    assert!(
        harness.query_by_label(NAME).is_none(),
        "reopening reads the templates again"
    );
}

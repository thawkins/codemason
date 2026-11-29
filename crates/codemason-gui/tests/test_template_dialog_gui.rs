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

/// A scratch directory under `target/temp` holding one project template.
///
/// # Arguments
///
/// * `name` - a unique suffix, so two tests never share a directory.
struct Scratch {
    dir: std::path::PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/temp")
            .join(format!("template-dialog-{name}-{}", std::process::id()));
        // A leftover from an interrupted run would otherwise leak into it.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".codemason/templates")).expect("template dir");
        // A template's body is the file's whole content; `{{arguments}}` is
        // replaced by the dialog's arguments field.
        std::fs::write(
            dir.join(".codemason/templates/greet.md"),
            "Hello {{arguments}}!\n",
        )
        .expect("template file");
        Self { dir }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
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
    let (_runtime, harness) = opened(&scratch.dir);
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
    let (_runtime, mut harness) = opened(&scratch.dir);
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
    let (_runtime, mut harness) = opened(&scratch.dir);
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
    let (_runtime, mut harness) = opened(&scratch.dir);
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

//! Tests for the research Create dialog drawn on its own (R-36 to R-38): the
//! name suggested from the topic, model dropdowns over the configured models,
//! tab badges, the error line that leads to its field, and Ctrl+Enter as the
//! only key that starts a run.

#[path = "support_material.rs"]
mod support_material;

use std::sync::{Arc, Mutex};

use codemason_app_core::app::research_menu::{CreateContext, ResearchCreate};
use codemason_gui::dialogs::research_create::{
    ADVANCED_LABEL, NAME_LABEL, OK_CREATE, TOPIC_LABEL, open, show,
};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// What the dialog handed over, once it has.
type Started = Arc<Mutex<Option<ResearchCreate>>>;

/// A harness drawing the Create dialog opened with `context`.
fn dialog(context: CreateContext) -> (Harness<'static>, Started) {
    let palette = support_material::palette();
    let started: Started = Arc::default();
    let slot = started.clone();
    let mut opened = Some(context);
    let mut harness = support_material::builder()
        .with_size(egui::vec2(900.0, 1300.0))
        .build_ui(move |ui| {
            let ctx = ui.ctx().clone();
            let ctx = &ctx;
            if let Some(context) = opened.take() {
                open(ctx, context);
            }
            if let Some(create) = show(ctx, &palette) {
                *slot.lock().expect("slot") = Some(create);
            }
        });
    harness.run();
    (harness, started)
}

/// Type `text` into the field labelled `label`, clicking it first.
fn type_into(harness: &mut Harness<'static>, label: &str, text: &str) {
    harness.get_by_label(label).click();
    harness.run();
    harness.get_by_label(label).type_text(text);
    harness.run();
}

/// R-36: the name follows the topic until the reader types one.
#[test]
fn test_research_create_dialog_suggests_the_name_from_the_topic() {
    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "Rust async runtimes");
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("rust-async-runtimes")
    );
    type_into(&mut harness, NAME_LABEL, "-x");
    type_into(&mut harness, TOPIC_LABEL, " more");
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("rust-async-runtimes-x"),
        "a name the reader typed is kept"
    );
}

/// R-36: a model option offers the configured models.
#[test]
fn test_research_create_dialog_offers_configured_models() {
    let mut context = CreateContext {
        models: vec!["acme:small".to_string(), "acme:large".to_string()],
        ..CreateContext::default()
    };
    context
        .defaults
        .insert("--research-model", "acme:small".to_string());
    let (mut harness, started) = dialog(context);
    type_into(&mut harness, TOPIC_LABEL, "models");
    harness.get_by_label(ADVANCED_LABEL).click();
    harness.run();
    harness.get_by_label("Models").click();
    harness.run();
    harness.get_by_label("Research model").click();
    harness.run();
    harness.get_by_label("Default (acme:small)");
    harness
        .get_by_role_and_label(Role::MenuItem, "acme:large")
        .click();
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    let create = started.lock().expect("slot").take().expect("started");
    assert_eq!(create.text("--research-model"), "acme:large");
}

/// R-37: a tab says when one of its fields is wrong or how many it changes,
/// and the error line opens the field's tab and focuses it.
#[test]
fn test_research_create_dialog_badges_tabs_and_leads_to_the_error() {
    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "badges");
    harness.get_by_label(ADVANCED_LABEL).click();
    harness.run();
    harness.get_by_label("Limits").click();
    harness.run();
    // The first Limits field, inside the tab's scrolled area.
    type_into(&mut harness, "Fetch concurrency", "5");
    harness.get_by_label("Limits, 1 changed");
    harness.get_by_label("Run").click();
    harness.run();
    type_into(&mut harness, "Iterations", "3x");
    harness.get_by_label("Run, has an error");
    // Go elsewhere, then follow the error line back.
    harness.get_by_label("Options").click();
    harness.run();
    harness
        .get_by_label("invalid value for `--iterations 3x`: expected an integer")
        .click();
    harness.run();
    assert!(
        harness.get_by_label("Iterations").is_focused(),
        "the error line focuses its field on its tab"
    );
}

/// R-38: Enter in a field does not start the run; Ctrl+Enter does.
#[test]
fn test_research_create_dialog_starts_only_on_ctrl_enter() {
    let (mut harness, started) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "enter");
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(
        started.lock().expect("slot").is_none(),
        "Enter starts nothing"
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::Enter);
    harness.run();
    assert!(
        started.lock().expect("slot").is_some(),
        "Ctrl+Enter starts the run"
    );
}

/// PR 244 review: a three-way option's Default segment names the value the
/// configuration gives it, as the model dropdowns do.
#[test]
fn test_research_create_dialog_tri_switch_names_its_default() {
    let mut context = CreateContext::default();
    context.defaults.insert("--clarify", "on".to_string());
    let (mut harness, _started) = dialog(context);
    type_into(&mut harness, TOPIC_LABEL, "clarify");
    harness.get_by_label(ADVANCED_LABEL).click();
    harness.run();
    harness.get_by_label("Options").click();
    harness.run();
    assert!(
        harness.query_all_by_label("Default (on)").next().is_some(),
        "the Clarify Default segment names the configured value"
    );
}

/// Gaps G1/G6: Tags and the site lists are chip inputs: a typed value becomes
/// a chip on Enter, a chip's remove button drops it, and the run gets one
/// flag per chip.
#[test]
fn test_research_create_dialog_tags_and_sites_are_chips() {
    use codemason_gui::material::editable::remove_label;
    let (mut harness, started) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "chips");
    harness.get_by_label(ADVANCED_LABEL).click();
    harness.run();
    // Tags and its chips sit below the tab's scrolled area (more Run
    // options came after this was written), so each is scrolled into view
    // before it is clicked.
    harness.get_by_label("Tags").scroll_to_me();
    harness.run();
    type_into(&mut harness, "Tags", "rust, gui");
    harness.key_press(Key::Enter);
    harness.run();
    harness.get_by_label(&remove_label("rust"));
    harness.get_by_label(&remove_label("gui")).scroll_to_me();
    harness.run();
    harness.get_by_label(&remove_label("gui")).click();
    harness.run();
    harness.get_by_label("Sources").click();
    harness.run();
    // The field is below the tab's scrolled area, so it is focused through
    // its accessibility node rather than clicked.
    let sites = harness.get_by_label("Only these sites");
    sites.focus();
    sites.type_text("docs.rs");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    let create = started.lock().expect("slot").clone().expect("started");
    assert_eq!(create.lines("--tag"), vec!["rust".to_string()]);
    assert_eq!(create.lines("--site"), vec!["docs.rs".to_string()]);
}

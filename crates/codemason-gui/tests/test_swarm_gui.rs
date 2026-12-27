//! Tests for the Swarm dialog (`codemason_gui::dialogs::swarm`): the Agent
//! tab's Swarm sits after Loop and opens it, Ok starts a swarm with the prompt
//! (through `App::start_swarm`, not `/swarm <prompt>` text), a blank prompt
//! cannot be sent, and Cancel or Esc closes it running nothing. Enter in the
//! field works like Ok, and reopening the dialog starts from an empty field.

#[path = "support/mod.rs"]
mod support;

#[path = "support_material.rs"]
#[allow(dead_code)] // Only its palette and harness builder are used here.
mod support_material;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::swarm::{
    CANCEL_SWARM, OK_SWARM, PROMPT_LABEL, SWARM_TITLE, goal, is_open, open, show,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::palette::Palette;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window with the Swarm dialog opened from the Agent tab. The
/// runtime is returned so it outlives the harness.
fn opened() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    opened_with(|_| {})
}

/// [`opened`], after `configure` has adjusted the App (a test that needs a
/// selected model, which a swarm decomposition requires).
fn opened_with(
    configure: impl FnOnce(&mut codemason_app_core::app::App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    configure(&mut app);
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
    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Swarm").click();
    harness.run();
    (runtime, harness)
}

/// What [`rig`] drives: the palette it draws with, and the goals the dialog
/// handed over.
struct Rig {
    palette: Palette,
    goals: Vec<String>,
}

/// The dialog alone, opened, without a window around it.
fn rig() -> Harness<'static, Rig> {
    let mut harness = support_material::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(
            |ui, rig: &mut Rig| rig.goals.extend(show(ui.ctx(), &rig.palette)),
            Rig {
                palette: support_material::palette(),
                goals: Vec::new(),
            },
        );
    open(&harness.ctx);
    harness.run();
    harness
}

#[test]
fn test_swarm_follows_loop_in_the_agent_tab() {
    let agent = TABS.iter().find(|t| t.label == "Agent").expect("Agent tab");
    let items: Vec<_> = agent.groups.iter().flat_map(|g| g.items.iter()).collect();
    let labels: Vec<_> = items.iter().map(|i| i.label).collect();
    let at = labels.iter().position(|l| *l == "Loop").expect("Loop");
    assert_eq!(labels[at + 1], "Swarm");
    assert_eq!(items[at + 1].action, RibbonAction::Menu(MenuAction::Swarm));
}

#[test]
fn test_swarm_goal_trims_and_rejects_blank() {
    // The dialog hands over the goal itself, never a `/swarm ...` line.
    assert_eq!(goal("  add tests  ").as_deref(), Some("add tests"));
    assert_eq!(goal(""), None);
    assert_eq!(goal(" \t "), None);
}

#[test]
fn test_swarm_ribbon_opens_dialog_with_focused_field() {
    let (_runtime, harness) = opened();
    assert!(is_open(&harness.ctx));
    assert!(harness.query_all_by_label(SWARM_TITLE).next().is_some());
    assert!(harness.get_by_label(PROMPT_LABEL).is_focused());
}

#[test]
fn test_swarm_ok_runs_swarm_with_the_prompt() {
    // The decomposition is one LLM call, so it needs a model selected.
    let (_runtime, mut harness) = opened_with(|app| {
        app.session.selected_model = Some("anthropic/claude-sonnet-4".to_string());
    });
    harness
        .get_by_label(PROMPT_LABEL)
        .type_text("write the docs");
    harness.run();
    harness.get_by_label(OK_SWARM).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    let app = harness.state().app();
    let swarm = app.session.swarm_state.as_ref();
    assert!(swarm.is_some(), "Ok did not start a swarm");
    assert_eq!(swarm.expect("armed").prompt, "write the docs");
    assert!(
        app.session.input.is_empty(),
        "the prompt is not consumed as command text"
    );
}

#[test]
fn test_swarm_ok_without_a_model_reports_and_arms_nothing() {
    // No model: the goal cannot be decomposed, so no swarm is armed. Arming
    // one anyway would leave a swarm that never progresses.
    let (_runtime, mut harness) = opened();
    harness
        .get_by_label(PROMPT_LABEL)
        .type_text("write the docs");
    harness.run();
    harness.get_by_label(OK_SWARM).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    let app = harness.state().app();
    assert!(
        app.session.swarm_state.is_none(),
        "a swarm with no model cannot decompose"
    );
    assert_eq!(
        app.status,
        status_text::SWARM_NEEDS_MODEL,
        "the refusal is reported"
    );
}

#[test]
fn test_swarm_ok_does_nothing_on_a_blank_prompt() {
    let (_runtime, mut harness) = opened();
    harness.get_by_label(OK_SWARM).click();
    harness.run();
    assert!(is_open(&harness.ctx));
    assert!(harness.state().app().session.swarm_state.is_none());
}

#[test]
fn test_swarm_cancel_closes_without_running() {
    let (_runtime, mut harness) = opened();
    harness
        .get_by_label(PROMPT_LABEL)
        .type_text("write the docs");
    harness.run();
    harness.get_by_label(CANCEL_SWARM).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(harness.state().app().session.swarm_state.is_none());
}

#[test]
fn test_swarm_esc_closes_without_running() {
    let (_runtime, mut harness) = opened();
    harness
        .get_by_label(PROMPT_LABEL)
        .type_text("write the docs");
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(harness.state().app().session.swarm_state.is_none());
}

#[test]
fn test_swarm_enter_in_the_field_submits() {
    let mut harness = rig();
    harness
        .get_by_label(PROMPT_LABEL)
        .type_text("survey the crates");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert_eq!(harness.state().goals, ["survey the crates"]);
}

#[test]
fn test_swarm_whitespace_prompt_is_refused() {
    let mut harness = rig();
    assert!(
        harness
            .get_by_label(OK_SWARM)
            .accesskit_node()
            .is_disabled()
    );
    // Whitespace is still blank, for Ok and for Enter.
    harness.get_by_label(PROMPT_LABEL).type_text("   ");
    harness.run();
    assert!(
        harness
            .get_by_label(OK_SWARM)
            .accesskit_node()
            .is_disabled()
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(is_open(&harness.ctx), "a blank goal closed the dialog");
    assert_eq!(harness.state().goals, Vec::<String>::new());
}

#[test]
fn test_swarm_reopening_starts_from_an_empty_field() {
    let mut harness = rig();
    harness.get_by_label(PROMPT_LABEL).type_text("gone");
    harness.run();
    harness.get_by_label(CANCEL_SWARM).click();
    harness.run();
    assert!(!is_open(&harness.ctx));

    open(&harness.ctx);
    harness.run();
    harness.get_by_label(PROMPT_LABEL).type_text("kept");
    harness.run();
    harness.get_by_label(OK_SWARM).click();
    harness.run();
    assert_eq!(harness.state().goals, ["kept"]);
}

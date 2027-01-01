//! Tests for the GUI dialogs (`codemason_gui::dialogs`): the permission
//! dialog, the model picker, the provider setup dialog and the `?` keyboard
//! shortcuts panel, plus the modal keyboard and focus rules around them.
//!
//! Every test drives the whole [`Shell`] frame, so the dialog dispatch, the
//! key router and app-core's key handling are exercised together. GUI
//! assertions use egui_kittest accessibility queries only (no snapshots).
//! Each test owns a tokio runtime that it does not enter while the harness
//! runs, because the shell drives `App::handle_key` with `Handle::block_on`.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_agent::permission::PermissionDecision;
use codemason_app_core::app::{
    App, ModelPickerEntry, PERMISSION_ANSWER_DELAY, ProviderSetupStep, WorkflowRunLink,
};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::model_picker::{
    CAPABILITY_REASONING, CAPABILITY_TEXT, CAPABILITY_TOOLS, CAPABILITY_VISION, FAVORITE_MARK,
    FILTER_LABEL, MODEL_PICKER_TITLE, MODELS_LABEL, filter_field_id,
};
use codemason_gui::dialogs::permission::{
    ALLOW, ALLOW_ALWAYS, CHANGES_LABEL, COMMAND_LABEL, DENY, PERMISSION_TITLE,
};
use codemason_gui::dialogs::provider::{CONTINUE, PROVIDER_CHOICE_LABEL, SELECT_PROVIDER_TITLE};
use codemason_gui::dialogs::shortcuts::{CLOSE as SHORTCUTS_CLOSE, SHORTCUTS_TITLE};
use codemason_gui::dialogs::{ActiveDialog, active};
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::diff::OPEN_DIFF;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use tokio::sync::mpsc::UnboundedSender;

/// The session the tests' permission requests belong to.
const SESSION: &str = "session-dialogs";

/// A shell over `app` with sources attached, the sender of its agent-event
/// queue, and the runtime driving it.
fn rig(
    configure: impl FnOnce(&mut App),
) -> (
    tokio::runtime::Runtime,
    UnboundedSender<Event>,
    Harness<'static, Shell>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        // The permission answer delay reads a frozen clock that only
        // `wait_shown` moves.
        app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
        configure(&mut app);
        app
    };
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, events_tx, harness)
}

/// The agent asks for permission, as `Event::PermissionRequested`.
fn request_permission(events: &UnboundedSender<Event>, id: &str) {
    events
        .send(Event::PermissionRequested {
            session_id: SESSION.to_string(),
            request_id: id.to_string(),
            permission: "bash".to_string(),
            description: "rm -rf target/temp/x".to_string(),
            options: Vec::new(),
            tool_call: None,
            timeout_secs: None,
        })
        .expect("send permission request");
}

/// The first `PermissionReplied` the App published on its bus.
fn reply(
    bus: &mut tokio::sync::broadcast::Receiver<Event>,
) -> Option<(String, bool, PermissionDecision)> {
    while let Ok(event) = bus.try_recv() {
        if let Event::PermissionReplied {
            request_id,
            allowed,
            decision,
            ..
        } = event
        {
            return Some((request_id, allowed, decision));
        }
    }
    None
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

/// Press and release `key` with its typed text, as egui-winit sends them.
fn type_key(harness: &mut Harness<'static, Shell>, key: egui::Key, text: Option<&str>) {
    let input = harness.input_mut();
    input.events.push(key_event(key, true));
    if let Some(text) = text {
        input.events.push(egui::Event::Text(text.to_string()));
    }
    input.events.push(key_event(key, false));
    harness.run();
}

/// Move app-core's frozen test clock past the answer delay
/// (`PERMISSION_ANSWER_DELAY`), so the shown permission request can be
/// answered, then draw a frame. Nothing sleeps.
fn wait_shown(harness: &mut Harness<'static, Shell>) {
    harness
        .state_mut()
        .app_mut()
        .advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
    harness.run();
}

/// The ids of the `PermissionReplied` events the App published so far.
fn reply_ids(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    let mut ids = Vec::new();
    while let Some((id, _, _)) = reply(bus) {
        ids.push(id);
    }
    ids
}

/// The agent's reply to `id` comes back through the bus.
fn reply_returns(events: &UnboundedSender<Event>, id: &str) {
    events
        .send(Event::PermissionReplied {
            session_id: SESSION.to_string(),
            request_id: id.to_string(),
            allowed: true,
            decision: PermissionDecision::Once,
        })
        .expect("send reply");
}

/// A model picker entry with `id` and `name` and no thinking levels, so
/// Enter selects it directly.
fn model(id: &str, name: &str) -> ModelPickerEntry {
    ModelPickerEntry {
        provider_id: "openai".to_string(),
        id: id.to_string(),
        name: name.to_string(),
        context_window: 128_000,
        max_output: None,
        cost_input: 1.0,
        cost_output: 2.0,
        reasoning: false,
        vision: false,
        tool_use: true,
        thinking_levels: Vec::new(),
        thinking_config: None,
        cost_tier: "Low".to_string(),
        cost_multiplier: "1x".to_string(),
        max_context_window: None,
    }
}

/// Open the model picker over three models, `GPT-4o` (between the two
/// Sonnets) highlighted.
fn open_model_picker(app: &mut App) {
    app.provider_setup = Some(ProviderSetupStep::SelectModel {
        provider_id: "openai".to_string(),
        provider_name: "OpenAI (GPT)".to_string(),
        models: vec![
            model("sonnet-4", "Claude Sonnet 4"),
            model("gpt-4o", "GPT-4o"),
            model("sonnet-3", "Claude Sonnet 3"),
        ],
        selected: 1,
    });
}

/// The selected model the App saved, as `provider/model`.
fn selected_model(harness: &Harness<'static, Shell>) -> Option<String> {
    harness.state().app().session.selected_model.clone()
}

/// Whether a model row headed `name` is shown.
///
/// A row is one Material list item named by its headline, and the headline is
/// also drawn as a label inside it, so the query names the row's role rather
/// than matching both nodes.
fn row_shown(harness: &Harness<'static, Shell>, name: &str) -> bool {
    harness
        .query_by_role_and_label(Role::ListItem, name)
        .is_some()
}

#[test]
fn test_permission_dialog_allow_once_resolves_request() {
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    request_permission(&events, "req-1");
    harness.run();
    wait_shown(&mut harness);
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, PERMISSION_TITLE)
            .is_none(),
        "the request is a card in the transcript, not a dialog"
    );
    assert!(
        harness.query_by_label(ALLOW).is_some(),
        "the request shows its card with Allow"
    );

    harness.get_by_label(ALLOW).click();
    harness.run();

    let (id, allowed, decision) = reply(&mut bus).expect("the App replied");
    assert_eq!(id, "req-1");
    assert!(allowed);
    assert_eq!(decision, PermissionDecision::Once);

    // The agent's reply comes back through the bus, as in the running app.
    events
        .send(Event::PermissionReplied {
            session_id: SESSION.to_string(),
            request_id: id,
            allowed,
            decision,
        })
        .expect("send reply");
    harness.run();
    assert!(harness.state().app().session.permission_queue.is_empty());
    assert!(
        harness.query_by_label(ALLOW).is_none(),
        "the resolved request takes its card away"
    );
}

#[test]
fn test_permission_dialog_always_and_deny_buttons_reply() {
    for (button, allowed, decision) in [
        (ALLOW_ALWAYS, true, PermissionDecision::Always),
        (DENY, false, PermissionDecision::Deny),
    ] {
        let (_rt, events, mut harness) = rig(|_| {});
        let mut bus = harness.state().app().event_bus.subscribe();
        request_permission(&events, "req-2");
        harness.run();
        wait_shown(&mut harness);

        harness.get_by_label(button).click();
        harness.run();

        assert_eq!(
            reply(&mut bus),
            Some(("req-2".to_string(), allowed, decision)),
            "{button}"
        );
    }
}

#[test]
fn test_permission_dialog_keys_answer_like_the_tui() {
    for (key, text, allowed, decision) in [
        (egui::Key::Y, "y", true, PermissionDecision::Once),
        (egui::Key::A, "a", true, PermissionDecision::Always),
        (egui::Key::N, "n", false, PermissionDecision::Deny),
    ] {
        let (_rt, events, mut harness) = rig(|_| {});
        let mut bus = harness.state().app().event_bus.subscribe();
        request_permission(&events, "req-3");
        harness.run();
        wait_shown(&mut harness);

        type_key(&mut harness, key, Some(text));

        assert_eq!(
            reply(&mut bus),
            Some(("req-3".to_string(), allowed, decision)),
            "key {text}"
        );
        assert_eq!(
            harness.state().app().session.input,
            "",
            "the answer key never types into the prompt"
        );
    }
}

#[test]
fn test_model_picker_filter_narrows_list() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, MODEL_PICKER_TITLE)
            .is_some()
    );
    assert!(row_shown(&harness, "GPT-4o"));
    assert!(row_shown(&harness, "Claude Sonnet 4"));

    // Typed as egui-winit sends it: each press with its text.
    for (key, text) in [
        (egui::Key::S, "S"),
        (egui::Key::O, "O"),
        (egui::Key::N, "N"),
    ] {
        type_key(&mut harness, key, Some(text));
    }
    harness.run();

    assert_eq!(
        harness.get_by_label(FILTER_LABEL).value().as_deref(),
        Some("SON"),
        "the focused filter takes the typing"
    );
    assert!(
        !row_shown(&harness, "GPT-4o"),
        "the filter hides the models that do not match"
    );
    assert!(row_shown(&harness, "Claude Sonnet 4"));
    assert!(row_shown(&harness, "Claude Sonnet 3"));
    assert!(
        harness
            .query_by_role_and_label(Role::List, MODELS_LABEL)
            .is_some()
    );

    // The App's highlight left the hidden GPT-4o for the first shown row.
    assert!(matches!(
        harness.state().app().provider_setup,
        Some(ProviderSetupStep::SelectModel { selected: 0, .. })
    ));

    // Down moves within the shown rows (over the hidden GPT-4o); Enter
    // selects the highlighted one, through app-core's own Enter.
    type_key(&mut harness, egui::Key::ArrowDown, None);
    type_key(&mut harness, egui::Key::Enter, None);
    assert_eq!(
        selected_model(&harness).as_deref(),
        Some("openai/sonnet-3"),
        "the second shown model, not the hidden one between"
    );
}

#[test]
fn test_model_picker_fuzzy_filter_matches_a_subsequence() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();
    harness.get_by_label(FILTER_LABEL).type_text("gpt4");
    harness.run();
    harness.run();
    assert!(row_shown(&harness, "GPT-4o"));
    assert!(!row_shown(&harness, "Claude Sonnet 4"));
    assert!(!row_shown(&harness, "Claude Sonnet 3"));
}

#[test]
fn test_model_picker_rows_show_capabilities_and_context_window() {
    /// `model` with its capabilities and context window set, so one row can
    /// be told from the other by what it carries.
    fn configured(
        id: &str,
        context_window: usize,
        vision: bool,
        tool_use: bool,
        reasoning: bool,
    ) -> ModelPickerEntry {
        ModelPickerEntry {
            context_window,
            vision,
            tool_use,
            reasoning,
            ..model(id, id)
        }
    }
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::SelectModel {
            provider_id: "openai".to_string(),
            provider_name: "OpenAI (GPT)".to_string(),
            models: vec![
                configured("gpt-4o", 128_000, true, true, false),
                configured("o3", 200_000, false, false, true),
            ],
            selected: 0,
        });
    });
    harness.run();

    // The context window is on the supporting line, beside the cost tier.
    assert_eq!(
        harness.query_all_by_label_contains("128K context").count(),
        1,
        "GPT-4o's context window"
    );
    assert_eq!(
        harness.query_all_by_label_contains("200K context").count(),
        1,
        "o3's context window"
    );

    // The capabilities are badges: Text on every row, and one badge per
    // capability the model has.
    assert_eq!(
        harness.query_all_by_label(CAPABILITY_TEXT).count(),
        2,
        "every model takes a text prompt"
    );
    assert_eq!(harness.query_all_by_label(CAPABILITY_VISION).count(), 1);
    assert_eq!(harness.query_all_by_label(CAPABILITY_TOOLS).count(), 1);
    assert_eq!(harness.query_all_by_label(CAPABILITY_REASONING).count(), 1);

    // The row is still one list item named by its model, so a click on any
    // of its lines selects it.
    assert!(
        harness
            .query_by_role_and_label(Role::ListItem, "gpt-4o")
            .is_some()
    );
    assert!(
        harness
            .query_by_role_and_label(Role::ListItem, "o3")
            .is_some()
    );

    // The three lines fit the row: the first row's badges (the rows' badges
    // come in row order) end above its bottom edge rather than clipping.
    let row = harness
        .get_by_role_and_label(Role::ListItem, "gpt-4o")
        .rect();
    for capability in [CAPABILITY_TEXT, CAPABILITY_VISION, CAPABILITY_TOOLS] {
        let badge = harness
            .get_all_by_label(capability)
            .next()
            .unwrap_or_else(|| panic!("{capability} badge"))
            .rect();
        assert!(
            row.contains_rect(badge),
            "the {capability} badge sits inside the row: {badge:?} in {row:?}"
        );
    }
}

#[test]
fn test_model_picker_row_shows_advertised_max_context_window() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::SelectModel {
            provider_id: "openai_account".to_string(),
            provider_name: "OpenAI Account (ChatGPT)".to_string(),
            models: vec![ModelPickerEntry {
                context_window: 272_000,
                max_context_window: Some(872_000),
                ..model("gpt-6.3-astra", "GPT-6.3-Astra")
            }],
            selected: 0,
        });
    });
    harness.run();

    assert_eq!(
        harness.query_all_by_label_contains("872K context").count(),
        1,
        "the row shows the model's advertised maximum"
    );
    assert_eq!(
        harness.query_all_by_label_contains("272K context").count(),
        0,
        "the runtime budget is not what the picker shows"
    );
}

#[test]
fn test_model_picker_ctrl_f_marks_a_favourite_first() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();
    let input = harness.input_mut();
    for pressed in [true, false] {
        input.events.push(egui::Event::Key {
            key: egui::Key::F,
            physical_key: Some(egui::Key::F),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        });
    }
    harness.run();
    harness.run();
    assert_eq!(
        harness.state().app().favorite_models(),
        vec!["openai/gpt-4o".to_string()]
    );
    let starred = format!("{FAVORITE_MARK} GPT-4o");
    assert!(row_shown(&harness, &starred), "the row is marked");
    assert!(matches!(
        &harness.state().app().provider_setup,
        Some(ProviderSetupStep::SelectModel { models, selected: 0, .. })
            if models[0].id == "gpt-4o"
    ));
}

#[test]
fn test_model_picker_enter_with_no_match_selects_nothing() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();

    harness
        .get_by_label(FILTER_LABEL)
        .type_text("no such model");
    harness.run();
    harness.run();
    type_key(&mut harness, egui::Key::Enter, None);

    assert_eq!(selected_model(&harness), None);
    assert_eq!(
        active(harness.state().app()),
        Some(ActiveDialog::ModelPicker),
        "the picker stays open"
    );
}

#[test]
fn test_model_picker_esc_closes_like_the_tui() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();

    type_key(&mut harness, egui::Key::Escape, None);

    assert!(harness.state().app().provider_setup.is_none());
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, MODEL_PICKER_TITLE)
            .is_none()
    );
}

#[test]
fn test_provider_dialog_saves_selection() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: 3,
            force_key_entry: false,
        });
    });
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SELECT_PROVIDER_TITLE)
            .is_some()
    );

    // Choose Ollama in the provider list, then continue.
    let highlighted = harness.get_by_role_and_label(Role::ListItem, "OpenAI (GPT)");
    assert_eq!(
        highlighted.accesskit_node().is_selected(),
        Some(true),
        "the App's highlight"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::List, PROVIDER_CHOICE_LABEL)
            .is_some()
    );
    harness.get_by_label("Ollama (Local)").click();
    harness.run();
    harness.get_by_label(CONTINUE).click();
    harness.run();

    let app = harness.state().app();
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
                if provider_id == "ollama"
        ),
        "the flow continues with the chosen provider: {:?}",
        app.provider_setup
    );
    assert!(
        App::get_configured_providers(&app.storage)
            .iter()
            .any(|p| p.id == "ollama"),
        "the chosen provider is saved as configured"
    );
}

#[test]
fn test_provider_dialog_double_click_chooses_a_list_entry() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: 3,
            force_key_entry: false,
        });
    });
    harness.run();

    // A double click highlights the entry and continues, as Enter does.
    let pos = harness.get_by_label("Ollama (Local)").rect().center();
    // Each click is one frame (press and release), so the two clicks are
    // one frame apart, inside egui's double-click delay.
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

    assert!(
        matches!(
            harness.state().app().provider_setup,
            Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
                if provider_id == "ollama"
        ),
        "the double-clicked provider is chosen: {:?}",
        harness.state().app().provider_setup
    );
}

#[test]
fn test_provider_dialog_typing_fills_the_key_field() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::EnterKey {
            provider_id: "openai".to_string(),
            provider_name: "OpenAI (GPT)".to_string(),
            key_field: codemason_app_core::input_field::InputField::new(),
            endpoint_field: codemason_app_core::input_field::InputField::new(),
            active_field: 0,
            error: None,
        });
    });
    harness.run();

    type_key(&mut harness, egui::Key::K, Some("k"));
    type_key(&mut harness, egui::Key::Num1, Some("1"));

    let app = harness.state().app();
    let Some(ProviderSetupStep::EnterKey { ref key_field, .. }) = app.provider_setup else {
        panic!("still entering the key: {:?}", app.provider_setup);
    };
    assert_eq!(key_field.text(), "k1", "each key press types once");
    assert_eq!(app.session.input, "", "the prompt behind it is untouched");
}

#[test]
fn test_shortcuts_panel_lists_app_core_shortcuts_and_esc_closes() {
    let (_rt, _events, mut harness) = rig(|_| {});
    harness.run();

    type_key(&mut harness, egui::Key::Questionmark, Some("?"));

    assert!(harness.state().app().show_shortcuts);
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SHORTCUTS_TITLE)
            .is_some()
    );
    for (keys, description) in codemason_app_core::shortcuts::KEYBINDINGS {
        assert!(
            harness.query_by_label(description).is_some(),
            "{keys}: {description}"
        );
    }

    type_key(&mut harness, egui::Key::Escape, None);
    assert!(!harness.state().app().show_shortcuts);
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SHORTCUTS_TITLE)
            .is_none()
    );
}

#[test]
fn test_shortcuts_panel_rows_are_material_list_items_with_the_key_trailing() {
    let (_rt, _events, mut harness) = rig(|app| app.show_shortcuts = true);
    harness.run();

    // The table is a Material list: one item per binding, the description as
    // the headline and the key chord as its trailing text, which reaches
    // assistive technology as the row's description.
    let (keys, description) = codemason_app_core::shortcuts::KEYBINDINGS[0];
    let row = harness.get_by_role_and_label(Role::ListItem, description);
    assert_eq!(
        row.accesskit_node().description().as_deref(),
        Some(keys),
        "the chord is the row's trailing text"
    );
    for (_, description) in codemason_app_core::shortcuts::KEYBINDINGS {
        harness.get_by_role_and_label(Role::ListItem, description);
    }

    // Its one button is the close ("X") in the headline, and it sends Esc.
    harness
        .get_by_role_and_label(Role::Button, SHORTCUTS_CLOSE)
        .click();
    harness.run();
    assert!(!harness.state().app().show_shortcuts);
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, SHORTCUTS_TITLE)
            .is_none()
    );
}

#[test]
fn test_dialog_dispatch_follows_app_core_key_priority() {
    let (_rt, events, mut harness) = rig(|app| app.show_shortcuts = true);
    request_permission(&events, "req-4");
    harness.run();

    // `handle_key` serves the shortcuts panel before the permission request.
    assert_eq!(active(harness.state().app()), Some(ActiveDialog::Shortcuts));
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, PERMISSION_TITLE)
            .is_none()
    );

    // Escape closes the panel and does not answer the request: the request stays
    // pending, drawn as its card in the transcript.
    type_key(&mut harness, egui::Key::Escape, None);
    assert_eq!(active(harness.state().app()), None);
    assert_eq!(harness.state().app().session.permission_queue.len(), 1);
    assert!(harness.query_by_label(ALLOW).is_some());
}

#[test]
fn test_modal_typing_never_reaches_the_prompt() {
    let (_rt, events, mut harness) = rig(|_| {});
    request_permission(&events, "req-5");
    harness.run();

    type_key(&mut harness, egui::Key::X, Some("x"));

    let prompt = harness.get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    assert!(!prompt.is_focused(), "the prompt does not take the focus");
    assert_eq!(harness.state().app().session.input, "");
}

#[test]
fn test_prompt_ime_preedit_is_dropped_when_a_modal_opens() {
    let (_rt, events, mut harness) = rig(|_| {});
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .type_text("ab");
    harness.run();
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "ni".to_string(),
        active_range_chars: None,
    }));
    harness.run();
    assert_eq!(
        harness.state().app().session.input,
        "abni",
        "the editor keeps the marked text in the buffer while composing"
    );

    request_permission(&events, "req-6");
    harness.run();

    let app = harness.state().app();
    assert_eq!(
        app.session.input, "ab",
        "the uncommitted composition is not left in the prompt"
    );
    assert_eq!(app.session.input_cursor, 2);
    assert!(
        !harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .is_focused(),
        "the dialog takes the keyboard from the prompt"
    );
}

#[test]
fn test_closing_a_dialog_gives_the_keyboard_back_to_the_prompt() {
    let (_rt, events, mut harness) = rig(|_| {});
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();
    request_permission(&events, "req-7");
    harness.run();
    wait_shown(&mut harness);
    type_key(&mut harness, egui::Key::Y, Some("y"));
    events
        .send(Event::PermissionReplied {
            session_id: SESSION.to_string(),
            request_id: "req-7".to_string(),
            allowed: true,
            decision: PermissionDecision::Once,
        })
        .expect("send reply");
    harness.run();
    harness.run();

    assert!(
        harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .is_focused()
    );
}

#[test]
fn test_permission_double_click_answers_once() {
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    request_permission(&events, "req-a");
    request_permission(&events, "req-b");
    harness.run();
    wait_shown(&mut harness);

    // Two clicks in one frame, then a third in the next frame.
    harness.get_by_label(ALLOW).click();
    harness.get_by_label(ALLOW).click();
    harness.run();
    harness.get_by_label(ALLOW).click();
    harness.run();
    assert_eq!(reply_ids(&mut bus), vec!["req-a"], "one answer, for req-a");

    // req-a's reply comes back and req-b is drawn: the second half of the
    // double-click lands on it and must not grant it.
    reply_returns(&events, "req-a");
    harness.run();
    harness.get_by_label(ALLOW).click();
    harness.run();
    assert_eq!(reply_ids(&mut bus), [] as [std::string::String; 0]);
    assert_eq!(
        harness.state().app().session.permission_queue.len(),
        1,
        "req-b stays pending until it is shown and answered"
    );

    wait_shown(&mut harness);
    harness.get_by_label(ALLOW).click();
    harness.run();
    assert_eq!(reply_ids(&mut bus), vec!["req-b"]);
}

#[test]
fn test_permission_double_y_answers_once() {
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    request_permission(&events, "req-c");
    request_permission(&events, "req-d");
    harness.run();
    wait_shown(&mut harness);

    type_key(&mut harness, egui::Key::Y, Some("y"));
    type_key(&mut harness, egui::Key::Y, Some("y"));
    assert_eq!(reply_ids(&mut bus), vec!["req-c"]);

    reply_returns(&events, "req-c");
    harness.run();
    type_key(&mut harness, egui::Key::Y, Some("y"));
    assert!(
        reply_ids(&mut bus).is_empty(),
        "req-d was not shown long enough"
    );
    assert_eq!(harness.state().app().session.permission_queue.len(), 1);

    wait_shown(&mut harness);
    type_key(&mut harness, egui::Key::Y, Some("y"));
    assert_eq!(reply_ids(&mut bus), vec!["req-d"]);
}

#[test]
fn test_provider_dialog_paste_fills_the_key_field() {
    let (_rt, _events, mut harness) = rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::EnterKey {
            provider_id: "openai".to_string(),
            provider_name: "OpenAI (GPT)".to_string(),
            key_field: codemason_app_core::input_field::InputField::new(),
            endpoint_field: codemason_app_core::input_field::InputField::new(),
            active_field: 0,
            error: None,
        });
    });
    harness.run();

    // egui-winit sends Ctrl+V as a Paste event alone.
    harness.event(egui::Event::Paste("sk-\rabc".to_string()));
    harness.run();

    let app = harness.state().app();
    let Some(ProviderSetupStep::EnterKey { ref key_field, .. }) = app.provider_setup else {
        panic!("still entering the key: {:?}", app.provider_setup);
    };
    assert_eq!(
        key_field.text(),
        "sk-abc",
        "pasted once, without the carriage return"
    );
    assert_eq!(app.session.input, "", "the prompt behind it is untouched");
}

/// Press Ctrl+C as egui-winit reports it: a `Copy` event with Ctrl held.
fn ctrl_c(harness: &mut Harness<'static, Shell>) {
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    harness
        .input_mut()
        .events
        .extend([egui::Event::ModifiersChanged(ctrl), egui::Event::Copy]);
    harness.run();
    harness
        .input_mut()
        .events
        .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.run();
}

#[test]
fn test_model_picker_ctrl_c_without_selection_arms_quit() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();
    harness.run();
    assert!(harness.get_by_label(FILTER_LABEL).is_focused());

    ctrl_c(&mut harness);

    assert!(
        harness.state().app().quit_armed,
        "with nothing selected Ctrl+C goes to the App, as from the prompt"
    );
}

#[test]
fn test_model_picker_ctrl_c_with_selection_copies() {
    let (_rt, _events, mut harness) = rig(open_model_picker);
    harness.run();
    for (key, text) in [(egui::Key::S, "s"), (egui::Key::O, "o")] {
        type_key(&mut harness, key, Some(text));
    }
    // Select the filter's text.
    let mut state = egui::TextEdit::load_state(&harness.ctx, filter_field_id()).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(2),
        )));
    state.store(&harness.ctx, filter_field_id());
    harness.run();

    ctrl_c(&mut harness);

    assert!(
        !harness.state().app().quit_armed,
        "Ctrl+C copies the filter's selection"
    );
}

#[test]
fn test_permission_lost_reply_still_advances_and_unlocks() {
    let (_rt, events, mut harness) = rig(|_| {});
    let mut bus = harness.state().app().event_bus.subscribe();
    request_permission(&events, "req-e");
    request_permission(&events, "req-f");
    harness.run();
    wait_shown(&mut harness);

    // The replies never come back through the bus (a lagged bridge).
    harness.get_by_label(ALLOW).click();
    harness.run();
    let app = harness.state().app();
    assert_eq!(
        app.session.permission_queue.front().map(|r| r.id.as_str()),
        Some("req-f"),
        "the dialog moves on to the next request"
    );

    wait_shown(&mut harness);
    harness.get_by_label(DENY).click();
    harness.run();
    assert_eq!(reply_ids(&mut bus), vec!["req-e", "req-f"]);
    let app = harness.state().app();
    assert!(app.session.permission_queue.is_empty());
    assert!(!app.is_input_locked(), "the input unlocks");
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, PERMISSION_TITLE)
            .is_none(),
        "the dialog closes"
    );
}

#[test]
fn test_permission_late_reply_keeps_the_next_request() {
    let (_rt, events, mut harness) = rig(|_| {});
    request_permission(&events, "req-g");
    request_permission(&events, "req-h");
    harness.run();
    wait_shown(&mut harness);
    type_key(&mut harness, egui::Key::Y, Some("y"));
    wait_shown(&mut harness);

    // req-g's reply arrives late, with req-h at the front and answerable.
    reply_returns(&events, "req-g");
    harness.run();

    let app = harness.state().app();
    assert_eq!(
        app.session.permission_queue.front().map(|r| r.id.as_str()),
        Some("req-h"),
        "the late reply removes nothing"
    );
    assert!(
        app.permission_answerable(),
        "and does not restart req-h's answer delay"
    );
}

/// The agent asks for permission for the call of `tool` with `input`, as
/// the session's permission check does.
fn request_for_call(
    events: &UnboundedSender<Event>,
    id: &str,
    description: &str,
    tool: &str,
    input: serde_json::Value,
) {
    events
        .send(Event::PermissionRequested {
            session_id: SESSION.to_string(),
            request_id: id.to_string(),
            permission: "edit".to_string(),
            description: description.to_string(),
            options: Vec::new(),
            tool_call: Some(codemason_types::event::PermissionToolCall {
                id: "call-1".to_string(),
                name: tool.to_string(),
                input,
                note: None,
            }),
            timeout_secs: None,
        })
        .expect("send permission request");
}

/// A sub-agent's request names the sub-agent even when the dialog shows a
/// command preview instead of the description (owner decision D-01).
#[test]
fn test_permission_dialog_names_the_subagent_beside_a_preview() {
    let (_rt, events, mut harness) = rig(|app| {
        app.active_tasks.push(codemason_agent::task::TaskEntry {
            id: "task-child".to_string(),
            parent_session_id: SESSION.to_string(),
            child_session_id: "child-1".to_string(),
            agent_name: "explore".to_string(),
            task_prompt: "look around".to_string(),
            model: None,
            background: true,
            detached: false,
            status: codemason_agent::task::TaskStatus::Running,
            result: None,
            error: None,
            created_at: chrono::Utc::now(),
            completed_at: None,
            reported: false,
            waiter_count: 0,
            output_file: None,
            report_status: codemason_agent::task::ReportStatus::default(),
            time_bound_secs: None,
        });
    });
    events
        .send(Event::PermissionRequested {
            session_id: "child-1".to_string(),
            request_id: "req-sub".to_string(),
            permission: "bash".to_string(),
            description: "Bash: rm".to_string(),
            options: Vec::new(),
            tool_call: Some(codemason_types::event::PermissionToolCall {
                id: "call-sub".to_string(),
                name: "Bash".to_string(),
                input: serde_json::json!({"command": "rm -rf target"}),
                note: None,
            }),
            timeout_secs: None,
        })
        .expect("send permission request");
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(COMMAND_LABEL);
    harness.get_by_label_contains("Asked by sub-agent explore");
}

/// The item of a For each step is not in the command, so the dialog shows it below.
#[test]
fn test_permission_dialog_shows_the_note_of_a_call_below_the_command() {
    let (_rt, events, mut harness) = rig(|_| {});
    events
        .send(Event::PermissionRequested {
            session_id: SESSION.to_string(),
            request_id: "req-item".to_string(),
            permission: "bash".to_string(),
            description: "Bash: wc".to_string(),
            options: Vec::new(),
            tool_call: Some(codemason_types::event::PermissionToolCall {
                id: "call-item".to_string(),
                name: "Bash".to_string(),
                input: serde_json::json!({"command": "wc -l \"$CODEMASON_ITEM\""}),
                note: Some("Item 3: docs/a.md".to_string()),
            }),
            timeout_secs: None,
        })
        .expect("send permission request");
    harness.run();
    wait_shown(&mut harness);
    let command = harness.get_by_label_contains("wc -l").rect();
    let note = harness.get_by_label_contains("Item 3: docs/a.md").rect();
    assert!(note.top() >= command.bottom(), "{note:?} {command:?}");
}

/// A workflow step's prompt names the workflow and the step above the preview.
#[test]
fn test_permission_dialog_names_the_workflow_step() {
    let (_rt, events, mut harness) = rig(|app| {
        app.workflow_runs
            .insert("run".to_string(), WorkflowRunLink::new(SESSION, SESSION));
        let step = ("run".to_string(), "flow / test".to_string());
        app.workflow_steps.insert("step".to_string(), step);
    });
    events
        .send(Event::PermissionRequested {
            session_id: "step".to_string(),
            request_id: "req-step".to_string(),
            permission: "bash".to_string(),
            description: "Bash: rm".to_string(),
            options: Vec::new(),
            tool_call: Some(codemason_types::event::PermissionToolCall {
                id: "call-step".to_string(),
                name: "Bash".to_string(),
                input: serde_json::json!({"command": "rm -rf target"}),
                note: None,
            }),
            timeout_secs: None,
        })
        .expect("send permission request");
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(COMMAND_LABEL);
    harness.get_by_label_contains("Asked by workflow flow / test");
}

#[test]
fn test_permission_dialog_shows_the_whole_diff_of_an_edit() {
    let old: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    let new = old
        .replace("line 2\n", "line two\n")
        .replace("line 18\n", "line eighteen\n");
    let (_rt, events, mut harness) = rig(|_| {});
    request_for_call(
        &events,
        "req-edit",
        "Edit: tool:Edit",
        "Edit",
        serde_json::json!({"file_path": "src/a.rs", "old_string": old, "new_string": new}),
    );
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(CHANGES_LABEL);
    // Both hunks are in the dialog; it does not send the reader to the Diff
    // pane, which would sit behind it.
    harness.get_by_label_contains("+ line two");
    harness.get_by_label_contains("+ line eighteen");
    assert!(harness.query_by_label(OPEN_DIFF).is_none());
}

#[test]
fn test_permission_dialog_shows_a_full_command() {
    let command = "cargo build --release && cargo nextest run --workspace";
    let (_rt, events, mut harness) = rig(|_| {});
    // A Bash prompt's description names only the command.
    request_for_call(
        &events,
        "req-bash",
        "Bash: cargo",
        "Bash",
        serde_json::json!({ "command": command }),
    );
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label(COMMAND_LABEL);
    harness.get_by_label(command);
}

#[test]
fn test_permission_dialog_without_a_call_shows_the_request() {
    let (_rt, events, mut harness) = rig(|_| {});
    request_permission(&events, "req-plain");
    harness.run();
    wait_shown(&mut harness);
    harness.get_by_label("Details:");
    harness.get_by_label("rm -rf target/temp/x");
    assert!(harness.query_by_label(COMMAND_LABEL).is_none());
    assert!(harness.query_by_label(CHANGES_LABEL).is_none());
}

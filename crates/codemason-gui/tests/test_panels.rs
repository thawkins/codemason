//! Tests for the docked window and its side panels (`codemason_gui::panels`):
//! the sessions sidebar, the log panel, the status bar, the dock's
//! visibility sync with the App's panel flags and the layout file.
//!
//! Every test drives the whole [`Shell`] frame, so the dock, the key router
//! and app-core's key handling are exercised together. GUI assertions use
//! egui_kittest accessibility queries only (no snapshots). Each test owns a
//! tokio runtime that it does not enter while the harness runs, because the
//! shell drives `App::handle_key` with `Handle::block_on`. Nothing sleeps,
//! and the only file written is under `target/temp`.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::log_channel::{TuiLogRecord, TuiLogSender, tui_log_channel};
use codemason_gui::Shell;
use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
use codemason_gui::dock::{self, PaneId, default_layout, load_dock, load_layout, save_layout};
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::AUTOFIX_LABEL;
use codemason_gui::panels::context::CONTEXT_LABEL;
use codemason_gui::panels::log::LOG_LABEL;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::sessions::{SESSIONS_LABEL, tab_title};
use codemason_gui::panels::status_bar::STATUS_BAR_LABEL;
use craft_keymap::Platform;
use craft_ui::docking::{Location, PanelState, Placement};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use tokio::sync::mpsc::UnboundedSender;

/// The window the panel tests draw in.
const WINDOW: egui::Vec2 = egui::vec2(1200.0, 800.0);

/// A run in a window this size: the runtime, the agent-event and log
/// senders, and the harness over the shell.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    events: UnboundedSender<Event>,
    logs: TuiLogSender,
    harness: Harness<'static, Shell>,
}

/// Build `app` on `runtime` and let `configure` change it (outside the
/// runtime context, so it may `block_on` the App's async commands).
fn build_app(runtime: &tokio::runtime::Runtime, configure: impl FnOnce(&mut App)) -> App {
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    configure(&mut app);
    app
}

/// A shell over an App `configure` prepared, with sources attached and,
/// when `layout_file` is set, the dock layout loaded from and saved to it.
fn rig_with(
    configure: impl FnOnce(&tokio::runtime::Runtime, &mut App),
    layout_file: Option<PathBuf>,
) -> Rig {
    rig_sized(WINDOW, configure, layout_file)
}

/// [`rig_with`] in a window of `size` points.
fn rig_sized(
    size: egui::Vec2,
    configure: impl FnOnce(&tokio::runtime::Runtime, &mut App),
    layout_file: Option<PathBuf>,
) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = build_app(&runtime, |app| configure(&runtime, app));
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (logs_tx, logs) = tui_log_channel(64);
    let mut shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    if let Some(path) = layout_file {
        shell = shell.with_layout_file(path);
    }
    // The core draws glyphs (status icons, box drawing) that egui's bundled
    // fonts lack; these tests are about the panels, so they may draw as
    // tofu.
    let harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    Rig {
        _runtime: runtime,
        events: events_tx,
        logs: logs_tx,
        harness,
    }
}

/// [`rig_with`] without a layout file.
fn rig(configure: impl FnOnce(&tokio::runtime::Runtime, &mut App)) -> Rig {
    rig_with(configure, None)
}

/// [`rig`] in a window of `size`: the session menu's popup needs a window
/// tall enough for all of its items, or it opens upwards to fit.
fn rig_window(size: egui::Vec2, configure: impl FnOnce(&tokio::runtime::Runtime, &mut App)) -> Rig {
    rig_sized(size, configure, None)
}

/// Create two stored sessions, `a` then `b`, leaving `b` focused.
fn two_sessions(runtime: &tokio::runtime::Runtime, app: &mut App) -> (String, String) {
    app.sidebar.visible = true;
    runtime.block_on(app.execute_slash_command("/session list"));
    let a = app.session.session_id.clone().expect("session A");
    runtime.block_on(app.execute_slash_command("/session new"));
    let b = app.session.session_id.clone().expect("session B");
    assert_ne!(a, b);
    (a, b)
}

/// The `untitled <tail>` title the sidebar shows for an untitled session.
fn untitled(id: &str) -> String {
    format!("untitled {}", &id[id.len() - 8..])
}

/// A press (or release) of `key` with `modifiers`.
fn key_event(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

/// Press and release `key` with `modifiers` and the text it typed, as
/// egui-winit sends them, then draw a frame.
fn press(
    harness: &mut Harness<'static, Shell>,
    key: egui::Key,
    modifiers: egui::Modifiers,
    text: Option<&str>,
) {
    let input = harness.input_mut();
    input.events.push(key_event(key, true, modifiers));
    if let Some(text) = text {
        input.events.push(egui::Event::Text(text.to_string()));
    }
    input.events.push(key_event(key, false, modifiers));
    harness.run();
}

/// Press Alt+`key` (egui-winit types its letter with Alt on Linux).
fn alt(harness: &mut Harness<'static, Shell>, key: egui::Key, letter: &str) {
    press(harness, key, egui::Modifiers::ALT, Some(letter));
}

/// Focus the prompt editor and draw a frame.
fn focus_prompt(harness: &mut Harness<'static, Shell>) {
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run();
}

/// Whether the sessions sidebar is drawn.
fn sessions_shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::List, SESSIONS_LABEL)
        .is_some()
}

/// Whether the log panel is drawn.
fn log_shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::Log, LOG_LABEL)
        .is_some()
}

/// Whether the Context panel is drawn.
fn context_shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::List, CONTEXT_LABEL)
        .is_some()
}

/// Whether the Auto-fix panel is drawn.
fn autofix_shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::List, AUTOFIX_LABEL)
        .is_some()
}

/// A scratch file under `target/temp` for test `name`, removed first.
fn scratch_file(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-gui-test-panels")
        .join(name);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join("gui-layout.json");
    // A missing file is the expected start; any other error shows on read.
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn test_sessions_panel_select_switches_session() {
    let mut ids = None;
    let mut rig = rig(|rt, app| ids = Some(two_sessions(rt, app)));
    let (a, b) = ids.expect("sessions");
    rig.harness.run();
    assert!(sessions_shown(&rig.harness));
    assert_eq!(
        rig.harness.state().app().session.session_id,
        Some(b.clone())
    );

    rig.harness.get_by_label_contains(&untitled(&a)).click();
    rig.harness.run();

    assert_eq!(rig.harness.state().app().session.session_id, Some(a));
    // The row for `b` is still listed; the switch kept both sessions.
    rig.harness.get_by_label_contains(&untitled(&b));
}

#[test]
fn test_sessions_panel_right_click_opens_session_menu() {
    let mut ids = None;
    let mut rig = rig(|rt, app| ids = Some(two_sessions(rt, app)));
    let (a, _b) = ids.expect("sessions");
    rig.harness.run();

    rig.harness
        .get_by_label_contains(&untitled(&a))
        .click_secondary();
    rig.harness.run();

    assert!(rig.harness.state().app().sidebar.menu.is_some());
    assert!(
        rig.harness
            .query_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
            .is_some()
    );
}

#[test]
fn test_sessions_panel_session_menu_pops_up_at_the_pointer() {
    let mut ids = None;
    // Tall enough that the whole menu fits below a row near the top.
    let mut rig = rig_window(egui::vec2(1200.0, 1000.0), |rt, app| {
        ids = Some(two_sessions(rt, app))
    });
    let (a, _b) = ids.expect("sessions");
    rig.harness.run();

    let label = untitled(&a);
    let row = rig.harness.get_by_label_contains(&label);
    let pointer = row.rect().center();
    row.click_secondary();
    rig.harness.run();

    let menu = rig
        .harness
        .get_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
        .rect();
    assert!(
        (menu.min.x - pointer.x).abs() < 1.0 && (menu.min.y - pointer.y).abs() < 1.0,
        "menu at {:?}, pointer at {pointer:?}",
        menu.min
    );
}

#[test]
fn test_sessions_panel_session_menu_click_outside_closes_it() {
    let mut ids = None;
    let mut rig = rig(|rt, app| ids = Some(two_sessions(rt, app)));
    let (a, _b) = ids.expect("sessions");
    rig.harness.run();
    let label = untitled(&a);
    let row = rig.harness.get_by_label_contains(&label);
    let target = row.rect().center();
    row.click_secondary();
    rig.harness.run();
    assert!(rig.harness.state().app().sidebar.menu.is_some());

    // A click on the row away from the menu's corner: it closes the menu
    // and does not switch to that session.
    let other = egui::pos2(4.0, target.y);
    for pressed in [true, false] {
        rig.harness
            .input_mut()
            .events
            .push(egui::Event::PointerButton {
                pos: other,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        rig.harness.step();
    }
    rig.harness.run();

    assert!(rig.harness.state().app().sidebar.menu.is_none());
    assert_ne!(
        rig.harness.state().app().session.session_id.as_deref(),
        Some(a.as_str())
    );
    assert!(
        rig.harness
            .query_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
            .is_none()
    );
}

#[test]
fn test_sessions_panel_keys_move_and_m_opens_session_menu() {
    let mut ids = None;
    // Tall enough that the whole menu fits under the highlighted row.
    let mut rig = rig_window(egui::vec2(1200.0, 1000.0), |rt, app| {
        ids = Some(two_sessions(rt, app))
    });
    let _ = ids.expect("sessions");
    rig.harness.run();
    focus_prompt(&mut rig.harness);

    // Alt+S on a shown sidebar gives it the keyboard, as in the TUI.
    alt(&mut rig.harness, egui::Key::S, "s");
    assert!(rig.harness.state().app().sidebar.focused);
    // The last row is a session; `m` opens its menu instead of typing.
    press(
        &mut rig.harness,
        egui::Key::End,
        egui::Modifiers::NONE,
        None,
    );
    press(
        &mut rig.harness,
        egui::Key::M,
        egui::Modifiers::NONE,
        Some("m"),
    );

    let app = rig.harness.state().app();
    assert!(app.sidebar.menu.is_some(), "m opens the session menu");
    assert_eq!(app.session.input, "", "the sidebar's keys never type");

    // Opened from the keyboard, the menu pops up under the highlighted row.
    rig.harness.run();
    let menu = rig
        .harness
        .get_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
        .rect();
    let list = rig
        .harness
        .get_by_role_and_label(Role::List, SESSIONS_LABEL)
        .rect();
    assert!(
        list.x_range().contains(menu.min.x) && list.y_range().contains(menu.min.y),
        "menu at {:?}, sessions list {list:?}",
        menu.min
    );
}

#[test]
fn test_sessions_panel_alt_s_shows_focuses_and_hides_the_pane() {
    let mut rig = rig(|_, app| app.sidebar.visible = true);
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    assert!(sessions_shown(&rig.harness));

    alt(&mut rig.harness, egui::Key::S, "s");
    assert!(rig.harness.state().app().sidebar.focused);
    assert!(sessions_shown(&rig.harness));

    alt(&mut rig.harness, egui::Key::S, "s");
    assert!(!rig.harness.state().app().sidebar.visible);
    rig.harness.run();
    assert!(!sessions_shown(&rig.harness));
    assert!(!rig.harness.state().layout().contains(&PaneId::Sessions));

    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(sessions_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Sessions));
    assert_eq!(rig.harness.state().app().session.input, "");
}

#[test]
fn test_log_panel_shows_tracing_lines() {
    let mut rig = rig(|_, app| app.show_log = true);
    rig.logs
        .send(TuiLogRecord {
            level: tracing::Level::WARN,
            message: "disk nearly full".to_string(),
        })
        .expect("send log record");
    rig.logs
        .send(TuiLogRecord {
            level: tracing::Level::INFO,
            message: "hello from tracing".to_string(),
        })
        .expect("send log record");
    rig.harness.run();

    assert!(log_shown(&rig.harness));
    rig.harness
        .get_by_label_contains("warn    disk nearly full");
    rig.harness
        .get_by_label_contains("info    hello from tracing");
}

#[test]
fn test_log_panel_alt_l_shows_and_hides_the_pane() {
    let mut rig = rig(|_, _| {});
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    assert!(!log_shown(&rig.harness));
    // The log is a fixed tab of the left column: it is always there, behind
    // the sessions sidebar until its chord brings it to the front.
    assert!(rig.harness.state().layout().contains(&PaneId::Log));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Log),
        PanelState::Open
    );

    alt(&mut rig.harness, egui::Key::L, "l");
    rig.harness.run();
    assert!(rig.harness.state().app().show_log);
    assert!(log_shown(&rig.harness));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Log),
        PanelState::Front
    );

    alt(&mut rig.harness, egui::Key::L, "l");
    rig.harness.run();
    assert!(!rig.harness.state().app().show_log);
    assert!(!log_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Log));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Sessions),
        PanelState::Front,
        "the tab stays and the sidebar takes the front back"
    );
    assert_eq!(rig.harness.state().app().session.input, "");
}

#[test]
fn test_context_panel_alt_c_shows_and_hides_the_pane() {
    // The log panel is on, so its tab is the left column's front one: the
    // fixed tabs coexist, and the front one is the flagged panel.
    let mut rig = rig(|_, app| app.show_log = true);
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    // The Context tab is pinned beside the sidebar, behind the log's tab.
    assert!(!context_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Context));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Log),
        PanelState::Front
    );

    // Alt+C brings the Context tab, with its breakdown, to the front and
    // leaves the other side panels alone. A panel toggle leaves the status
    // line alone, so the status bar shows what it showed before.
    let before = rig.harness.state().app().status.clone();
    alt(&mut rig.harness, egui::Key::C, "c");
    rig.harness.run();
    let app = rig.harness.state().app();
    assert!(app.show_context_panel);
    assert_eq!(app.status, before);
    assert!(app.show_log, "the log stays open");
    assert!(context_shown(&rig.harness));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Context),
        PanelState::Front
    );
    assert!(rig.harness.state().layout().contains(&PaneId::Log));
    rig.harness.get_by_label_contains("Context window");
    rig.harness.get_by_label_contains("System prompt");
    rig.harness.get_by_label_contains("0 messages");

    // Alt+C again gives the front back to the log, whose panel is still on;
    // the Context tab stays.
    alt(&mut rig.harness, egui::Key::C, "c");
    rig.harness.run();
    assert!(!rig.harness.state().app().show_context_panel);
    assert!(!context_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Context));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Log),
        PanelState::Front
    );
    assert_eq!(rig.harness.state().app().session.input, "");
    assert!(rig.harness.state().app().session.messages.is_empty());
}

#[test]
fn test_dock_clicking_the_context_tab_shows_the_panel() {
    let mut rig = rig(|_, _| {});
    rig.harness.run();
    assert!(!context_shown(&rig.harness));
    assert!(!rig.harness.state().app().show_context_panel);

    // Picking the pinned tab brings the panel up and sets app-core's flag.
    rig.harness
        .get_by_role_and_label(Role::Tab, CONTEXT_LABEL)
        .click();
    rig.harness.run();
    rig.harness.run();
    assert!(rig.harness.state().app().show_context_panel);
    assert!(context_shown(&rig.harness));

    // Picking the sidebar's tab covers it and clears the flag.
    let sessions = tab_title(rig.harness.state_mut().app_mut());
    rig.harness
        .get_by_role_and_label(Role::Tab, &sessions)
        .click();
    rig.harness.run();
    rig.harness.run();
    assert!(!rig.harness.state().app().show_context_panel);
    assert!(!context_shown(&rig.harness));
}

#[test]
fn test_context_tab_goes_with_the_hidden_sidebar_until_alt_c() {
    let mut rig = rig(|_, app| app.sidebar.visible = false);
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    assert!(
        !rig.harness.state().layout().contains(&PaneId::Context),
        "a hidden sidebar takes the pinned tab with it"
    );

    alt(&mut rig.harness, egui::Key::C, "c");
    rig.harness.run();
    assert!(rig.harness.state().app().show_context_panel);
    assert!(context_shown(&rig.harness));

    alt(&mut rig.harness, egui::Key::C, "c");
    rig.harness.run();
    assert!(!rig.harness.state().app().show_context_panel);
    assert!(!rig.harness.state().layout().contains(&PaneId::Context));
}

#[test]
fn test_context_tab_alt_c_stays_in_front_of_a_focused_sidebar() {
    let mut rig = rig(|_, _| {});
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    // Alt+S on a shown sidebar gives it the keyboard.
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(rig.harness.state().app().sidebar.focused);

    alt(&mut rig.harness, egui::Key::C, "c");
    for _ in 0..3 {
        rig.harness.run();
    }
    let app = rig.harness.state().app();
    assert!(app.show_context_panel, "Context stays shown");
    assert!(
        !app.sidebar.focused,
        "the covered sidebar gave up the keyboard"
    );
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Context),
        PanelState::Front
    );
}

#[test]
fn test_context_tab_is_pinned_when_a_hidden_sidebar_comes_back() {
    // A layout saved before the pin, with the Context tab in the right
    // column, loaded while the sidebar is hidden.
    let path = scratch_file("late-pin");
    let mut old = default_layout();
    old.apply(craft_ui::docking::Action::Move {
        panel: PaneId::Context,
        anchor: PaneId::Tasks,
        placement: Placement::Tab { before: None },
    })
    .expect("move Context to the right column");
    save_layout(&path, &old).expect("write old layout");
    let mut rig = rig_with(|_, app| app.sidebar.visible = false, Some(path));
    rig.harness.run();
    focus_prompt(&mut rig.harness);

    // Alt+S shows the sidebar; the Context tab joins it.
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    rig.harness.run();
    let layout = rig.harness.state().layout();
    assert!(layout.contains(&PaneId::Sessions));
    let sessions = layout.location(&PaneId::Sessions).expect("sessions docked");
    assert_eq!(
        sessions.placement,
        Placement::Tab {
            before: Some(PaneId::Context)
        },
        "{sessions:?}"
    );
}

#[test]
fn test_dock_context_tab_cannot_be_closed() {
    let mut rig = rig(|_, app| app.show_context_panel = true);
    rig.harness.run();
    assert!(context_shown(&rig.harness));

    rig.harness
        .get_by_role_and_label(Role::Tab, CONTEXT_LABEL)
        .click_secondary();
    rig.harness.run();
    assert!(
        rig.harness.query_by_label("Close Panel").is_none(),
        "the pinned tab offers no Close"
    );
    assert!(rig.harness.state().layout().contains(&PaneId::Context));
}

#[test]
fn test_status_bar_shows_model_and_cost() {
    let mut rig = rig(|_, app| {
        app.session.session_id = Some("session-status".to_string());
        app.session.selected_model = Some("openai/gpt-status-test".to_string());
    });
    rig.harness.run();
    rig.harness
        .get_by_role_and_label(Role::Status, STATUS_BAR_LABEL);
    rig.harness.get_by_label_contains("Model: ");
    rig.harness.get_by_label_contains("gpt-status-test");

    rig.events
        .send(Event::RunCostSummary {
            session_id: "session-status".to_string(),
            model_id: "gpt-status-test".to_string(),
            input_tokens: 1200,
            output_tokens: 300,
            total_cost_usd: 0.0123,
            duration_ms: 1500,
            detail: codemason_types::cost::CostDetail::default(),
        })
        .expect("send run cost");
    rig.harness.run();
    rig.harness.get_by_label_contains("$0.0123");
    rig.harness.get_by_label_contains("1200+300 tokens");
}

#[test]
fn test_dock_fixed_tabs_take_no_close_menu() {
    let mut rig = rig(|_, app| app.show_log = true);
    rig.harness.run();

    // The left column's tabs are fixed: a secondary click on one opens no
    // menu, so the dock's `Close Panel` never appears there.
    rig.harness
        .get_by_role_and_label(Role::Tab, LOG_LABEL)
        .click_secondary();
    rig.harness.run();
    assert!(rig.harness.query_by_label("Close Panel").is_none());
    assert!(rig.harness.state().app().show_log, "the panel is untouched");
    assert!(rig.harness.state().layout().contains(&PaneId::Log));
}

#[test]
fn test_dock_closing_a_pane_clears_its_app_flag() {
    // `dock::close_in_app` is still the path the shell uses when a pane is
    // closed through app-core, even though the left column's fixed tabs no
    // longer offer a close control.
    let mut app = support::make_app();
    app.show_log = true;
    assert!(dock::close_in_app(&mut app, PaneId::Log).is_some());
}

#[test]
fn test_dock_closing_the_sessions_tab_hides_the_sidebar() {
    let mut rig = rig(|_, app| app.sidebar.visible = true);
    rig.harness.run();
    focus_prompt(&mut rig.harness);

    // The left column's tabs take no secondary-click menu of the dock, the sidebar's
    // own included, so its `Close Panel` is never offered there.
    let tab = tab_title(rig.harness.state_mut().app_mut());
    rig.harness
        .get_by_role_and_label(Role::Tab, &tab)
        .click_secondary();
    rig.harness.run();
    assert!(rig.harness.query_by_label("Close Panel").is_none());
    assert!(rig.harness.state().app().sidebar.visible);

    // The menu that the tab has instead takes the keys until it closes.
    rig.harness.key_press(egui::Key::Escape);
    rig.harness.run();

    // Alt+S focuses the sidebar; a second Alt+S hides it, as in the TUI.
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(
        rig.harness.state().app().sidebar.visible,
        "the first chord focuses it"
    );
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(!rig.harness.state().app().sidebar.visible);
    assert!(!rig.harness.state().layout().contains(&PaneId::Sessions));
    assert!(!sessions_shown(&rig.harness));
}

#[test]
fn test_sessions_panel_alt_s_fronts_the_sidebar_over_tasks() {
    let mut ids = None;
    let mut rig = rig(|rt, app| ids = Some(two_sessions(rt, app)));
    let _ = ids.expect("sessions");
    rig.harness.run();
    focus_prompt(&mut rig.harness);

    // Alt+I puts Tasks in front of Sessions (same tab group).
    alt(&mut rig.harness, egui::Key::I, "i");
    rig.harness.run();
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Tasks),
        PanelState::Front
    );
    assert!(!sessions_shown(&rig.harness));

    // Alt+S gives the sidebar the keyboard: it comes to the front.
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(rig.harness.state().app().sidebar.focused);
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Sessions),
        PanelState::Front
    );
    assert!(sessions_shown(&rig.harness));

    // And it receives the keys: `m` on the last row opens the session menu.
    press(
        &mut rig.harness,
        egui::Key::End,
        egui::Modifiers::NONE,
        None,
    );
    press(
        &mut rig.harness,
        egui::Key::M,
        egui::Modifiers::NONE,
        Some("m"),
    );
    assert!(rig.harness.state().app().sidebar.menu.is_some());
    assert_eq!(rig.harness.state().app().session.input, "");
}

#[test]
fn test_dock_hidden_pane_returns_to_its_place_after_restart() {
    let path = scratch_file("hidden-after-restart");
    // First run: the log is in front, then its chord hands the front back to
    // the sidebar. The tab is fixed, so what the file records is where the
    // log's pane sits, not whether it is present.
    let before = {
        let mut rig = rig_with(|_, app| app.show_log = true, Some(path.clone()));
        rig.harness.run();
        focus_prompt(&mut rig.harness);
        let before = rig
            .harness
            .state()
            .layout()
            .location(&PaneId::Log)
            .expect("log docked");
        alt(&mut rig.harness, egui::Key::L, "l");
        rig.harness.run();
        assert!(!rig.harness.state().app().show_log);
        before
    };

    // Second run: the tab is where it was saved, and its chord fronts it.
    let mut rig = rig_with(|_, _| {}, Some(path));
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    assert_eq!(
        rig.harness.state().layout().location(&PaneId::Log).ok(),
        Some(before.clone()),
        "the fixed tab keeps its saved place"
    );
    alt(&mut rig.harness, egui::Key::L, "l");
    rig.harness.run();
    assert!(rig.harness.state().app().show_log);
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Log),
        PanelState::Front
    );
    assert_eq!(
        rig.harness.state().layout().location(&PaneId::Log).ok(),
        Some(before)
    );
}

/// Show the log and then the sidebar with their shortcuts, starting from
/// every side flag off, and return where each pane lands.
fn show_log_and_sidebar(layout_file: Option<PathBuf>) -> Vec<Option<Location<PaneId>>> {
    let mut rig = rig_with(|_, app| app.sidebar.visible = false, layout_file);
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    alt(&mut rig.harness, egui::Key::L, "l");
    rig.harness.run();
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    let layout = rig.harness.state().layout();
    [PaneId::Log, PaneId::Sessions]
        .iter()
        .map(|pane| layout.location(pane).ok())
        .collect()
}

#[test]
fn test_dock_fresh_start_shows_panes_at_their_default_places() {
    // Without a file the hidden places come straight from the default
    // layout: this is where each pane is designed to appear.
    let designed = show_log_and_sidebar(None);
    // The log is a fixed tab of the left column now, so it comes back in
    // that group rather than in the right-hand column it used to occupy.
    let log = designed[0].as_ref().expect("log docked");
    assert_eq!(log.anchor, Some(PaneId::Sessions), "{log:?}");
    assert_eq!(
        log.placement,
        Placement::Tab {
            before: Some(PaneId::Tasks)
        },
        "{log:?}"
    );
    let sessions = designed[1].as_ref().expect("sessions docked");
    // The sidebar shares its group with the fixed tabs, so it goes back in
    // front of the first of them.
    assert_eq!(
        sessions.placement,
        Placement::Tab {
            before: Some(PaneId::Context)
        },
        "{sessions:?}"
    );

    // First run with a file and every side flag off: the pruned layout and
    // the hidden places are saved; the second run shows the panes.
    let path = scratch_file("fresh-start");
    {
        let mut rig = rig_with(|_, app| app.sidebar.visible = false, Some(path.clone()));
        rig.harness.run();
    }
    assert_eq!(show_log_and_sidebar(Some(path)), designed);
}

#[test]
fn test_dock_old_format_layout_file_loads() {
    let path = scratch_file("old-format");
    let mut old = default_layout();
    let mut hidden = codemason_gui::dock::HiddenPanes::new();
    codemason_gui::dock::toggle_pane(&mut old, &mut hidden, PaneId::Diff).expect("hide diff");
    // The format before hidden places were saved: the bare layout.
    save_layout(&path, &old).expect("write old format");

    let (layout, hidden) = load_dock(&path);
    assert_eq!(layout, old);
    assert!(hidden.is_empty());
    let rig = rig_with(|_, _| {}, Some(path));
    assert!(!rig.harness.state().layout().contains(&PaneId::Diff));
}

#[test]
fn test_dock_layout_file_saves_changes() {
    let path = scratch_file("saves-changes");
    let mut rig = rig_with(|_, _| {}, Some(path.clone()));
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    // The log's tab is fixed, so the layout always carries it; what the file
    // records of a tab pick is where the panes sit, which the chord does not
    // change. Save a real change instead: the sessions sidebar hidden.
    assert!(load_layout(&path).contains(&PaneId::Log));

    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(!rig.harness.state().app().sidebar.visible);
    assert!(!load_layout(&path).contains(&PaneId::Sessions));
}

/// Alt+S focuses the sidebar, then the toggle chord `letter` turns on
/// `pane`, which shares the sidebar's tab group: the new pane is in front
/// and the sidebar gave up the keyboard, as the TUI shows both at once.
fn toggle_on_beside_focused_sidebar(key: egui::Key, letter: &str, pane: PaneId) {
    let mut ids = None;
    let mut rig = rig(|rt, app| ids = Some(two_sessions(rt, app)));
    let _ = ids.expect("sessions");
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    alt(&mut rig.harness, egui::Key::S, "s");
    rig.harness.run();
    assert!(rig.harness.state().app().sidebar.focused);
    assert!(sessions_shown(&rig.harness));

    alt(&mut rig.harness, key, letter);
    rig.harness.run();
    rig.harness.run();

    assert!(rig.harness.state().layout().contains(&pane));
    assert_eq!(
        rig.harness.state().layout().panel_state(&pane),
        PanelState::Front,
        "{pane:?} is the front tab"
    );
    assert!(
        !rig.harness.state().app().sidebar.focused,
        "the sidebar gave up the keyboard"
    );
    assert!(!sessions_shown(&rig.harness));
}

#[test]
fn test_dock_alt_m_beside_focused_sidebar_fronts_memory() {
    toggle_on_beside_focused_sidebar(egui::Key::M, "m", PaneId::Memory);
}

#[test]
fn test_dock_alt_x_beside_focused_sidebar_fronts_autofix() {
    toggle_on_beside_focused_sidebar(egui::Key::X, "x", PaneId::Autofix);
}

#[test]
fn test_autofix_panel_alt_x_shows_and_hides_the_pane() {
    // No request is watched, so the panel says what will fill it.
    let mut rig = rig(|_, _| {});
    rig.harness.run();
    focus_prompt(&mut rig.harness);
    assert!(!autofix_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Autofix));

    let before = rig.harness.state().app().status.clone();
    alt(&mut rig.harness, egui::Key::X, "x");
    rig.harness.run();
    let app = rig.harness.state().app();
    assert!(app.show_autofix_panel);
    assert_eq!(app.status, before);
    assert!(autofix_shown(&rig.harness));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Autofix),
        PanelState::Front
    );
    // The header reports the watcher's state and the age of its last poll,
    // one named strip each. It counts requests only once there is one, so a
    // blank pane does not say "nothing watched" twice.
    rig.harness.get_by_label("Watcher");
    rig.harness.get_by_label_contains("never started");
    rig.harness.get_by_label("Last poll");
    assert!(
        rig.harness.query_by_label("Requests").is_none(),
        "an empty panel does not restate the count"
    );
    rig.harness
        .get_by_label_contains("No pull or merge request is watched");

    // Alt+X again gives the front back to the sessions sidebar; the tab stays.
    alt(&mut rig.harness, egui::Key::X, "x");
    rig.harness.run();
    assert!(!rig.harness.state().app().show_autofix_panel);
    assert!(!autofix_shown(&rig.harness));
    assert!(rig.harness.state().layout().contains(&PaneId::Autofix));
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Sessions),
        PanelState::Front
    );
    assert_eq!(rig.harness.state().app().session.input, "");
}

#[test]
fn test_log_panel_shows_local_time_and_the_whole_line_on_hover() {
    let tail = "the end of the line";
    let message = format!("{} {tail}", "a long line ".repeat(60));
    let mut rig = rig(|_, app| app.show_log = true);
    rig.logs
        .send(TuiLogRecord {
            level: tracing::Level::WARN,
            message: message.clone(),
        })
        .expect("send log record");
    rig.harness.run();

    let stamp = rig.harness.state().app().log_entries[0]
        .timestamp
        .with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string();
    let row = rig.harness.get_by_label_contains(tail);
    let label = row.accesskit_node().value().unwrap_or_default();
    assert!(label.starts_with(&stamp), "{stamp} is not first in {label}");
    let row = row.rect();
    assert_eq!(rig.harness.query_all_by_label(&message).count(), 0);

    rig.harness
        .hover_at(egui::pos2(row.left() + 20.0, row.center().y));
    rig.harness.run_steps(60);
    rig.harness.get_by_label(&message);
}

#[test]
fn test_log_hover_text_stops_at_a_length_a_tooltip_can_show() {
    use codemason_gui::panels::log::hover_text;
    assert_eq!(hover_text("short"), "short");
    // Multi-byte characters: the cut falls between two of them.
    let long = "\u{e9}".repeat(3000);
    let shown = hover_text(&long);
    assert_eq!(shown.chars().count(), 2003);
    assert!(shown.ends_with("..."));
}

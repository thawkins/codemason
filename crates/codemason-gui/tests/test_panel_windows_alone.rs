//! The panel windows go on while the desktop does not draw the main window, as
//! GNOME does while that is minimized.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::LogLevel;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{TearOff, WAITING, viewport_id};
use codemason_gui::panels::diff::MARK_REVIEWED;
use codemason_gui::panels::workflow_editor::STEPS_LABEL;
use codemason_gui::{SharedShell, Shell};
use craft_window::policy::{CaptionFamily, Captions, Frame};
use egui::{
    Event, Key, Modifiers, PointerButton, RawInput, ViewportCommand, ViewportId, ViewportInfo, pos2,
};
use rig::{CTRL, Rig, rig, rig_over};

/// What a window sends to call for a person when it does not get the focus.
const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);

/// A rig with a window for `pane`, whose main window is not drawn any more.
fn rig_without_main(pane: PaneId) -> Rig {
    let mut rig = rig();
    rig.tear_off(pane);
    rig.wait_without_main();
    rig
}

/// Log `text` and wake the main window, as an event of the agent does.
fn log_line(rig: &mut Rig, text: &str) {
    rig.act(|app| app.push_log(LogLevel::Info, text.to_string(), None));
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
}

/// Nobody does anything, so the window of `pane` is not drawn either.
#[track_caller]
fn assert_sleeps(rig: &mut Rig, pane: PaneId) {
    let id = viewport_id(pane);
    // The cursor of a text field that has the keyboard may blink.
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    // While something runs in the background, the App looks for it by itself.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while rig.app().has_pending_work() {
        assert!(std::time::Instant::now() < deadline, "work never ends");
        std::thread::sleep(std::time::Duration::from_millis(5));
        rig.wait_without_main();
    }
    for _ in 0..3 {
        rig.wait_without_main();
    }
    let before = rig.windows.frames(id);
    for _ in 0..3 {
        rig.wait_without_main();
    }
    assert_eq!(
        rig.windows.frames(id),
        before,
        "{pane:?} is drawn on and on"
    );
}

#[test]
fn a_window_shows_what_is_new() {
    let mut rig = rig_without_main(PaneId::Log);
    let log = viewport_id(PaneId::Log);
    let has_line = |rig: &Rig, text| rig.windows.has_label_with(log, text);
    for text in ["the first line", "the second line"] {
        assert!(!has_line(&rig, text));
        log_line(&mut rig, text);
        rig.wait_without_main();
        assert!(has_line(&rig, text), "{text}");
    }
}

#[test]
fn a_window_takes_clicks() {
    let mut rig = rig_without_main(PaneId::Diff);
    rig.windows.click(viewport_id(PaneId::Diff), MARK_REVIEWED);
    rig.wait_without_main();
    assert_eq!(rig.app().diff_pane.reviewed.len(), 1);
    assert_sleeps(&mut rig, PaneId::Diff);
}

#[test]
fn a_window_can_be_moved() {
    let frame = Frame::Integrated(Captions {
        family: CaptionFamily::Generic,
        layout: craft_window::Layout {
            left: Vec::new(),
            right: vec![craft_window::Button::Close],
        },
    });
    let mut rig = rig_over(crate::scratch_tempdir("panel-windows-"), frame);
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    rig.wait_without_main();
    rig.windows.commands(log);

    let start = pos2(200.0, 12.0);
    rig.windows.push(log, Event::PointerMoved(start));
    rig.windows.push(
        log,
        Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    );
    rig.wait_without_main();
    rig.windows
        .push(log, Event::PointerMoved(pos2(240.0, 60.0)));
    rig.wait_without_main();
    let commands = rig.windows.commands(log);
    assert!(
        commands.contains(&ViewportCommand::StartDrag),
        "{commands:?}"
    );
    // The desktop has taken the release of the button.
    assert_sleeps(&mut rig, PaneId::Log);
}

#[test]
fn a_workflow_is_loaded_in_its_window() {
    let mut rig = rig();
    let window = rig.tear_off_workflow();
    rig.wait_without_main();
    rig.in_workflow(&window, |app| app.edit_workflow("flow".to_string()));
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while rig.in_workflow(&window, |app| app.workflow_editor.document.is_none()) {
        assert!(std::time::Instant::now() < deadline, "never loaded");
        std::thread::sleep(std::time::Duration::from_millis(5));
        rig.wait_without_main();
    }
    rig.wait_without_main();
    let id = viewport_id(&window);
    assert!(rig.windows.has_label(id, STEPS_LABEL));
}

#[test]
fn a_closed_window_gets_out_of_sight_and_its_tab_comes_back() {
    for pane in [PaneId::Log, PaneId::Diff] {
        let mut rig = rig_without_main(pane);
        let id = viewport_id(pane);
        rig.windows.commands(id);
        rig.windows.ask_to_close(id);
        rig.wait_without_main();
        rig.wait_without_main();
        let commands = rig.windows.commands(id);
        let minimized = ViewportCommand::Minimized(true);
        let count = commands.iter().filter(|it| **it == minimized).count();
        assert_eq!(count, 1, "{pane:?}: {commands:?}");
        assert_sleeps(&mut rig, pane);

        rig.steps(2);
        assert_eq!(rig.windows.open(), [], "{pane:?}");
        assert!(rig.is_docked(pane), "{pane:?}");
    }
}

#[test]
fn a_window_closed_beside_the_main_one_is_not_minimized() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.tear_off(PaneId::Log);
    rig.windows.commands(log);
    rig.close_window(PaneId::Log);
    assert_eq!(rig.windows.open(), []);
    let commands = rig.windows.commands(log);
    let minimized = ViewportCommand::Minimized(true);
    assert!(!commands.contains(&minimized), "{commands:?}");
}

#[test]
fn a_dialog_calls_for_the_main_window() {
    // From a key in the window, and from outside.
    for has_key in [true, false] {
        let mut rig = rig_without_main(PaneId::Log);
        let log = viewport_id(PaneId::Log);
        rig.windows.commands(ViewportId::ROOT);
        if has_key {
            rig.windows.push(log, rig::press(CTRL, Key::P));
        } else {
            rig.act(|app| app.show_shortcuts = true);
            rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        }
        rig.wait_without_main();
        rig.wait_without_main();
        assert!(rig.windows.has_label(log, WAITING), "{has_key}");
        let commands = rig.windows.commands(ViewportId::ROOT);
        let count = |wanted| commands.iter().filter(|it| **it == wanted).count();
        assert_eq!(count(ViewportCommand::Focus), 1, "{commands:?}");
        // The desktop has not given it the focus.
        assert_eq!(count(ATTENTION), 1, "{commands:?}");
    }
}

#[test]
fn a_shortcut_to_a_tab_of_the_main_window_calls_for_it() {
    let mut rig = rig_without_main(PaneId::Log);
    rig.windows.commands(ViewportId::ROOT);
    let shortcut = rig::press(Modifiers::ALT, Key::Num1);
    rig.windows.push(viewport_id(PaneId::Log), shortcut);
    rig.wait_without_main();
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_sleeps(&mut rig, PaneId::Log);
}

#[test]
fn a_session_opened_in_a_window_calls_for_the_main_one() {
    let mut rig = rig_without_main(PaneId::Log);
    rig.windows.commands(ViewportId::ROOT);
    rig.act(|app| {
        app.session.session_id = Some("one".to_string());
        app.switch_to_session("one").expect("it is open");
    });
    assert!(rig.app().is_transcript_wanted());
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
}

#[test]
fn a_workflow_calls_for_its_window() {
    let mut rig = rig();
    let window = rig.tear_off_workflow();
    rig.tear_off(PaneId::Log);
    rig.wait_without_main();
    let workflow = viewport_id(&window);
    rig.windows.set_focused(workflow, false);
    rig.wait_without_main();
    rig.windows.commands(workflow);
    // It comes up by itself.
    rig.in_workflow(&window, |app| app.workflow_pane.raise = true);
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    let commands = rig.windows.commands(workflow);
    assert!(commands.contains(&ATTENTION), "{commands:?}");
}

#[test]
fn a_new_window_waits_for_the_main_one_and_calls_for_it() {
    let mut rig = rig_without_main(PaneId::Log);
    rig.windows.commands(ViewportId::ROOT);
    let tear = TearOff {
        pane: PaneId::Tasks,
        pointer: None,
    };
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state()
        .shell()
        .borrow_mut()
        .tear_off(&ctx, tear);
    ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Log)]);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    rig.steps(3);
    assert!(rig.windows.open().contains(&viewport_id(PaneId::Tasks)));
}

#[test]
fn a_window_changes_its_title() {
    let mut rig = rig();
    rig.act(|app| {
        // Without a model the size of the context window is this one.
        app.session.selected_model = None;
        app.session.agent_info.model = None;
        app.session.selected_model_ctx_window = Some(200_000);
        app.session.last_input_tokens = 0;
    });
    rig.tear_off(PaneId::Context);
    rig.wait_without_main();
    let id = viewport_id(PaneId::Context);
    rig.windows.commands(id);
    let before = codemason_gui::panels::context::tab_title(&rig.app());
    rig.app_mut().session.last_input_tokens = 50_000;
    let after = codemason_gui::panels::context::tab_title(&rig.app());
    assert_ne!(before, after);
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    let commands = rig.windows.commands(id);
    let titles = commands
        .iter()
        .filter(|it| matches!(it, ViewportCommand::Title(_)));
    assert_eq!(titles.collect::<Vec<_>>(), [&ViewportCommand::Title(after)]);

    // egui does not see that it changes back.
    rig.app_mut().session.last_input_tokens = 0;
    rig.steps(2);
    let commands = rig.windows.commands(id);
    let title = ViewportCommand::Title(before);
    assert!(commands.contains(&title), "{commands:?}");
}

#[test]
fn input_of_the_main_window_does_not_reach_another_one() {
    let rig = rig_without_main(PaneId::Log);
    let ctx = rig.harness.ctx.clone();
    let mut shared = SharedShell::new(Shell::new(support::make_app()));
    let input = |viewport_id, keys: &[Key]| RawInput {
        viewport_id,
        viewports: std::iter::once((viewport_id, ViewportInfo::default())).collect(),
        events: keys
            .iter()
            .map(|key| rig::press(Modifiers::NONE, *key))
            .collect(),
        ..RawInput::default()
    };
    let keys = |input: &RawInput| -> Vec<Key> {
        let keys = input.events.iter().filter_map(|event| match event {
            Event::Key { key, .. } => Some(*key),
            _ => None,
        });
        keys.collect()
    };
    // No frame of the main window sees A, so eframe puts it before B.
    let mut main = input(ViewportId::ROOT, &[Key::A]);
    eframe::App::raw_input_hook(&mut shared, &ctx, &mut main);
    let mut log = input(viewport_id(PaneId::Log), &[Key::A, Key::B]);
    eframe::App::raw_input_hook(&mut shared, &ctx, &mut log);
    assert_eq!(keys(&log), [Key::B]);
    let mut log = input(viewport_id(PaneId::Log), &[Key::C]);
    eframe::App::raw_input_hook(&mut shared, &ctx, &mut log);
    assert_eq!(keys(&log), [Key::C]);
    let mut main = input(ViewportId::ROOT, &[Key::D]);
    eframe::App::raw_input_hook(&mut shared, &ctx, &mut main);
    assert_eq!(keys(&main), [Key::A, Key::D]);
}

#[test]
fn a_docked_workflow_calls_for_the_main_window() {
    let mut rig = rig_without_main(PaneId::Log);
    rig.windows.commands(ViewportId::ROOT);
    rig.act(|app| {
        app.workflow_pane.raise = true;
        app.workflow_pane.asked_for = true;
    });
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    rig.wait_without_main();
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
}

#[test]
fn a_window_that_is_closed_and_opened_again_is_a_new_one() {
    let dir = crate::scratch_tempdir("panel-windows-");
    std::fs::write(
        dir.path().join("keys.json"),
        r#"{ "window.log": "Ctrl+F9" }"#,
    )
    .expect("write");
    let mut rig = rig_over(dir, Frame::Native);
    rig.tear_off(PaneId::Log);
    rig.tear_off(PaneId::Diff);
    let (log, diff) = (viewport_id(PaneId::Log), viewport_id(PaneId::Diff));
    rig.wait_without_main();
    rig.windows.ask_to_close(log);
    rig.wait_without_main();
    rig.windows.push(diff, rig::press(CTRL, Key::F9));
    rig.wait_without_main();
    // The desktop still has the one that was minimized, and egui would keep it.
    rig.harness.step();
    assert_eq!(rig.windows.open(), [diff]);
    rig.steps(3);
    assert!(rig.windows.open().contains(&log));
}

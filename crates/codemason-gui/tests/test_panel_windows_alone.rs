//! The panel windows go on while the desktop does not draw the main window, as
//! GNOME does while that is minimized.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::LogLevel;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WAITING, viewport_id};
use codemason_gui::panels::diff::MARK_REVIEWED;
use codemason_gui::panels::workflow_editor::STEPS_LABEL;
use craft_window::policy::{CaptionFamily, Captions, Frame};
use egui::{Event, Key, Modifiers, PointerButton, ViewportCommand, ViewportId, pos2};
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
}

#[test]
fn a_workflow_is_loaded_in_its_window() {
    let mut rig = rig_without_main(PaneId::Workflow);
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while rig.app().workflow_editor.document.is_none() {
        assert!(std::time::Instant::now() < deadline, "never loaded");
        std::thread::sleep(std::time::Duration::from_millis(5));
        rig.wait_without_main();
    }
    rig.wait_without_main();
    let id = viewport_id(PaneId::Workflow);
    assert!(rig.windows.has_label(id, STEPS_LABEL));
}

#[test]
fn a_closed_window_gets_out_of_sight_and_its_tab_comes_back() {
    for pane in [PaneId::Log, PaneId::Diff, PaneId::Workflow] {
        let mut rig = rig_without_main(pane);
        let id = viewport_id(pane);
        rig.windows.commands(id);
        rig.windows.ask_to_close(id);
        rig.wait_without_main();
        let commands = rig.windows.commands(id);
        let minimized = ViewportCommand::Minimized(true);
        assert!(commands.contains(&minimized), "{pane:?}: {commands:?}");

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
}

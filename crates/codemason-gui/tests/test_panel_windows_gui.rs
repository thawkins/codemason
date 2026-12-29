//! A tab gets a window of its own, and comes back when that is closed.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use codemason_app_core::status_text;
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dock::{PaneId, default_layout, load_dock};
use codemason_gui::panel_windows::{PanelWindows, WindowKey, viewport_id};
use codemason_gui::panels::diff::CLOSE_DIFF;
use codemason_gui::panels::workflow_editor::{ADD_AGENT, NAME_LABEL, STEPS_LABEL, settings};
use codemason_gui::shell::PROMPT_LABEL;
use codemason_gui::title_bar::CLOSE_LABEL;
use craft_ui::docking::PanelState;
use craft_window::policy::{CaptionFamily, Captions, Frame};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, ViewportCommand, pos2, vec2};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, PANES, Rig, beside, layout_file, press, rig, rig_over, rig_with};

// --------------------------------------------------------- opening and closing

#[test]
fn every_panel_opens_in_a_window_and_comes_back() {
    let mut rig = rig();
    for (pane, action) in PANES {
        let title = rig.find_tab(pane).expect("a tab");
        let place = rig.place_of(pane);

        rig.run(action);
        assert_eq!(rig.windows.open(), [viewport_id(pane)], "{pane:?}");
        assert_eq!(rig.windows.title(viewport_id(pane)), title);
        assert!(!rig.is_docked(pane), "{pane:?} has left the dock");

        rig.close_window(pane);
        assert_eq!(rig.windows.open(), [], "{pane:?}");
        assert_eq!(rig.place_of(pane), place, "{pane:?}");
        assert_eq!(rig.state_of(pane), PanelState::Front, "{pane:?}");
    }
}

#[test]
fn other_panes_cannot_be_torn_off() {
    let mut rig = rig();
    for pane in PaneId::ALL {
        let can = PANES.iter().any(|(it, _)| *it == pane);
        assert_eq!(pane.can_tear_off(), can, "{pane:?}");
    }
    let before = rig.shell().layout().clone();
    for pane in [
        PaneId::Messages,
        PaneId::Prompt,
        PaneId::Queue,
        PaneId::Workflow,
    ] {
        rig.tear_off(pane);
        assert_eq!(rig.windows.open(), [], "{pane:?}");
        assert_eq!(rig.shell().layout(), &before, "{pane:?}");
    }
    // That this is not because nothing can.
    rig.tear_off(PaneId::Log);
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Log)]);
}

#[test]
fn asking_again_opens_no_second_window() {
    let mut rig = rig();
    let log = viewport_id(PaneId::Log);
    rig.run("window.log");
    rig.windows.commands(log);

    rig.run("window.log");
    assert_eq!(rig.windows.open(), [log]);
    let commands = rig.windows.commands(log);
    for wanted in [ViewportCommand::Minimized(false), ViewportCommand::Focus] {
        assert!(commands.contains(&wanted), "{wanted:?} in {commands:?}");
    }
}

#[test]
fn a_diff_that_is_not_open_gets_no_window() {
    let mut rig = rig();
    rig.app_mut().diff_pane.shown = false;
    rig.steps(2);
    rig.run("window.diff");
    assert_eq!(rig.windows.open(), []);
    assert_eq!(rig.app().status, status_text::NO_DIFF_OPEN);
}

#[test]
fn hiding_the_sessions_keeps_the_window() {
    let mut rig = rig();
    rig.run("window.log");
    rig.press_with(Modifiers::ALT, Key::S);
    if rig.app().sidebar.visible {
        // The first press gave the sidebar the keyboard.
        rig.press_with(Modifiers::ALT, Key::S);
    }
    assert!(!rig.app().sidebar.visible);
    assert!(!rig.is_docked(PaneId::Tasks), "the left column is gone");
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Log)]);

    // The tab comes back all the same.
    rig.close_window(PaneId::Log);
    assert_eq!(rig.windows.open(), []);
    assert_eq!(rig.state_of(PaneId::Log), PanelState::Front);
    assert!(rig.app().show_log);
}

#[test]
fn closing_the_diff_closes_its_window() {
    let mut rig = rig();
    rig.run("window.diff");
    rig.click_in(PaneId::Diff, CLOSE_DIFF);
    rig.steps(5);
    assert_eq!(rig.windows.open(), []);
    assert!(!rig.app().diff_pane.shown);
    assert!(!rig.is_docked(PaneId::Diff), "the tab does not come back");
}

#[test]
fn bring_all_back_closes_every_window() {
    let mut rig = rig_with(&beside());
    let places = PANES.map(|(pane, _)| rig.place_of(pane));
    for (pane, _) in PANES {
        rig.tear_off(pane);
    }
    assert_eq!(rig.windows.open().len(), PANES.len());

    rig.run("window.bring_back");
    assert_eq!(rig.windows.open(), []);
    assert_eq!(PANES.map(|(pane, _)| rig.place_of(pane)), places);
}

#[test]
fn a_restart_has_every_tab_back() {
    // In the default layout, and where the person has put the workflow.
    for layout in [default_layout(), beside()] {
        let mut rig = rig_with(&layout);
        let torn = [PaneId::Workflow, PaneId::SessionMap, PaneId::Log];
        let places = torn.map(|pane| rig.place_of(pane));
        rig.tear_off_workflow();
        rig.tear_off(PaneId::SessionMap);
        rig.tear_off(PaneId::Log);
        assert_eq!(rig.windows.open().len(), torn.len());
        // Only what was saved with the windows open counts.
        std::fs::remove_file(layout_file(rig.dir.path())).expect("remove");
        rig.tear_off(PaneId::Tasks);

        let dir = rig.quit();
        let (saved, _) = load_dock(&layout_file(dir.path()));
        assert_eq!(saved.panel_state(&PaneId::Messages), PanelState::Front);
        let rig = rig_over(dir, Frame::Native);
        assert_eq!(rig.windows.open(), []);
        assert_eq!(torn.map(|pane| rig.place_of(pane)), places);
        assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    }
}

// ------------------------------------------------------------- the left column

#[test]
fn a_panel_in_front_leaves_the_front_and_comes_back_to_it() {
    let mut rig = rig();
    rig.press_with(Modifiers::ALT, Key::L);
    assert_eq!(rig.state_of(PaneId::Log), PanelState::Front);

    rig.run("window.log");
    assert!(!rig.app().show_log, "its flag is for the docked tab");
    assert_eq!(rig.state_of(PaneId::Sessions), PanelState::Front);

    // Another panel is in front meanwhile.
    rig.press_with(Modifiers::ALT, Key::I);
    assert!(rig.app().show_tasks_panel);
    rig.close_window(PaneId::Log);
    assert_eq!(rig.state_of(PaneId::Log), PanelState::Front);
    assert!(rig.app().show_log);
    assert!(!rig.app().show_tasks_panel);
}

#[test]
fn a_tab_that_comes_back_under_a_dialog_is_in_front_after_it() {
    let mut rig = rig();
    rig.app_mut().sidebar.visible = false;
    rig.run("window.log");
    rig.app_mut().show_shortcuts = true;
    rig.steps(2);

    rig.close_window(PaneId::Log);
    assert!(rig.app().show_shortcuts, "the dialog is still there");
    assert!(!rig.app().show_log, "it got no key");
    assert_eq!(rig.windows.open(), []);

    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!rig.app().show_shortcuts);
    assert!(rig.app().show_log);
    assert_eq!(rig.state_of(PaneId::Log), PanelState::Front);
}

#[test]
fn panels_in_windows_are_kept_fresh() {
    let mut rig = rig();
    let read_at = rig.app().autofix_panel_read_at;
    rig.run("window.autofix");
    assert!(!rig.app().show_autofix_panel);
    assert_ne!(rig.app().autofix_panel_read_at, read_at, "it is read again");

    rig.run("window.workflow");
    let workflow = rig.last_workflow_window();
    rig.in_workflow(&workflow, |app| app.workflow_side = WorkflowSide::Run);
    rig.harness.ctx.request_repaint();
    rig.step_until_in(&workflow, "it is in sight", |app| app.workflow_pane.shown);

    rig.run("window.context");
    assert!(!rig.app().show_context_panel);
    rig.step_until("the breakdown is there", |app| {
        app.session.context_snapshot_cache.is_some()
    });
}

#[test]
fn the_log_is_spooled_once() {
    let mut rig = rig();
    let entry = "said before the window";
    rig.act(|app| {
        app.push_log(
            codemason_app_core::app::LogLevel::Info,
            entry.to_string(),
            None,
        );
    });
    rig.press_with(Modifiers::ALT, Key::L);
    rig.run("window.log");
    rig.close_window(PaneId::Log);
    let spool = std::fs::read_to_string(rig.dir.path().join("log.log")).expect("the spool");
    assert_eq!(spool.matches(entry).count(), 1, "{spool}");
}

// ---------------------------------------------------------------- the workflow

#[test]
fn an_unsaved_workflow_survives_both_ways() {
    let mut rig = rig();
    rig.open_flow();
    let start = description(&rig);
    // In the editor in the dock.
    rig.press_with(Modifiers::ALT, Key::Num2);
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, settings::DESCRIPTION)
        .focus();
    rig.steps(3);
    rig.type_text("dock");
    assert_eq!(description(&rig), format!("{start}dock"));

    rig.run("window.workflow");
    let window = rig.last_workflow_window();
    assert_eq!(rig.windows.open(), [viewport_id(&window)]);
    assert_eq!(description_in(&rig, &window), format!("{start}dock"));
    // The settings are scrolled as they were in the dock.
    let at = (rig.windows).rect(viewport_id(&window), Role::Button, settings::ADD_INPUT);
    let up = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, 2000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(at.center()), up] {
        rig.windows.push(viewport_id(&window), event);
        rig.steps(5);
    }
    rig.click_in(&window, settings::DESCRIPTION);
    rig.windows
        .push(viewport_id(&window), press(CTRL, Key::End));
    rig.steps(2);
    rig.type_in(&window, " window");
    assert_eq!(description_in(&rig, &window), format!("{start}dock window"));
    assert_eq!(rig.app().session.input, "", "the prompt gets nothing");

    rig.close_window(&window);
    assert!(rig.app().workflow_question().is_none(), "it asks nothing");
    assert!(rig.app().workflow_editor.has_unsaved_changes());
    assert_eq!(description(&rig), format!("{start}dock window"));
    // Both are there to be taken back.
    rig.press_with(Modifiers::ALT, Key::Num2);
    let mut seen = Vec::new();
    while rig.document().can_undo() {
        rig.press_with(CTRL, Key::Z);
        seen.push(description(&rig));
        assert!(seen.len() < 20, "{seen:?}");
    }
    assert_eq!(description(&rig), start, "{seen:?}");
}

#[test]
fn input_that_waits_in_a_closing_window_does_not_reach_the_prompt() {
    for text in [Event::Text("x".into()), Event::Paste("x".into())] {
        let mut rig = rig();
        rig.open_flow();
        let workflow = rig.tear_off_workflow();
        let id = viewport_id(&workflow);
        rig.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        rig.steps(3);
        rig.type_text("draft");
        assert!(rig.windows.is_focused(id, STEPS_LABEL));

        // The text waits for the frame after the key, which the window never has.
        rig.windows.push(id, press(CTRL, Key::Z));
        rig.windows.push(
            id,
            Event::PointerButton {
                pos: pos2(5.0, 5.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        );
        rig.windows.push(id, text);
        rig.close_window(&workflow);
        assert_eq!(rig.windows.open(), []);
        assert_eq!(rig.app().session.input, "draft");

        // Nor does it come up in the next window of the workflow.
        let workflow = rig.tear_off_workflow();
        rig.close_window(&workflow);
        assert_eq!(rig.app().session.input, "draft");
    }
}

/// The description of the open workflow.
fn description(rig: &Rig) -> String {
    rig.document().workflow().description.clone()
}

/// The description of the workflow in `window`.
fn description_in(rig: &Rig, window: &WindowKey) -> String {
    rig.read_in(window, |document| document.workflow().description.clone())
}

#[test]
fn the_window_of_the_workflow_has_a_keyboard_of_its_own() {
    let mut rig = rig();
    rig.run("window.workflow");
    let workflow = rig.last_workflow_window();
    rig.wait_for_list_in(&workflow);
    let is_focused = |rig: &Rig| rig.windows.is_focused(viewport_id(&workflow), NAME_LABEL);
    assert!(is_focused(&rig), "the window that was opened");
    rig.type_text("a");
    assert_eq!(rig.app().session.input, "a", "the prompt has the main one");

    // What a command opens gets the keyboard of the window that shows it, also
    // when nothing there has it any more.
    rig.windows
        .push(viewport_id(&workflow), press(Modifiers::NONE, Key::Escape));
    rig.steps(3);
    assert!(!is_focused(&rig));
    rig.open_flow_in(&workflow);
    let list = STEPS_LABEL;
    assert!(rig.windows.is_focused(viewport_id(&workflow), list));
    rig.type_text("b");
    assert_eq!(rig.app().session.input, "ab");

    // Going to the transcript is about the main window only.
    rig.press_with(Modifiers::ALT, Key::Num1);
    assert!(rig.windows.is_focused(viewport_id(&workflow), list));
    rig.type_text("c");
    assert_eq!(rig.app().session.input, "abc");
    let prompt = rig
        .harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    assert!(prompt.is_focused());
}

#[test]
fn the_focused_sidebar_does_not_take_the_keyboard_of_the_window() {
    let mut rig = rig();
    rig.run("window.workflow");
    let workflow = rig.last_workflow_window();
    if !rig.app().sidebar.focused {
        rig.press_with(Modifiers::ALT, Key::S);
    }
    if !rig.app().sidebar.focused {
        rig.press_with(Modifiers::ALT, Key::S);
    }
    assert!(rig.app().sidebar.focused);
    rig.wait_for_list_in(&workflow);
    rig.click_in(&workflow, NAME_LABEL);
    assert!(rig.windows.is_focused(viewport_id(&workflow), NAME_LABEL));
    assert!(rig.app().sidebar.focused);
}

#[test]
fn a_press_in_the_window_changes_the_workflow() {
    let mut rig = rig();
    rig.open_flow();
    let before = rig.document().workflow().steps.len();
    rig.run("window.workflow");
    let window = rig.last_workflow_window();
    rig.click_in(&window, ADD_AGENT);
    rig.read_in(&window, |document| {
        assert_eq!(document.workflow().steps.len(), before + 1);
        assert!(matches!(document.selection(), Selection::Step(_)));
    });
}

#[test]
fn escape_ends_a_drag_in_the_window_and_leaves_its_keyboard() {
    let mut rig = rig();
    rig.open_flow();
    let text = rig.document().text().to_string();
    rig.run("window.workflow");
    let window = rig.last_workflow_window();
    let id = viewport_id(&window);
    assert!(rig.windows.is_focused(id, STEPS_LABEL));

    let from = rig
        .windows
        .rect(id, Role::Button, "build, command, ready")
        .center();
    let to = from + vec2(30.0, 40.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let drag = [
        Event::PointerMoved(from),
        button(from, true),
        Event::PointerMoved(from.lerp(to, 0.5)),
        Event::PointerMoved(to),
        press(Modifiers::NONE, Key::Escape),
        button(to, false),
    ];
    for event in drag {
        rig.windows.push(id, event);
        rig.steps(1);
    }
    rig.steps(3);
    let after = rig.read_in(&window, |document| document.text().to_string());
    assert_eq!(after, text, "the step is where it was");
    assert!(rig.windows.is_focused(id, STEPS_LABEL));
}

// ------------------------------------------------------------------ the window

#[test]
fn a_window_that_shows_nothing_new_asks_for_no_redraw() {
    let mut rig = rig();
    rig.run("window.tasks");
    rig.steps(20);
    let delay = rig.windows.repaint_delay(viewport_id(PaneId::Tasks));
    assert!(delay >= Duration::from_secs(1), "{delay:?}");
}

/// A frame that the app draws, with a close button at the right.
fn app_frame() -> Frame {
    Frame::Integrated(Captions {
        family: CaptionFamily::Generic,
        layout: craft_window::Layout {
            left: Vec::new(),
            right: vec![craft_window::Button::Close],
        },
    })
}

#[test]
fn the_window_has_the_frame_of_the_main_window() {
    let log = viewport_id(PaneId::Log);
    let mut native = rig();
    native.run("window.log");
    assert!(!native.windows.has_label(log, CLOSE_LABEL));
    drop(native);

    let dir = crate::scratch_tempdir("panel-windows-");
    let mut rig = rig_over(dir, app_frame());
    rig.run("window.log");
    rig.windows.commands(log);
    rig.click_in(PaneId::Log, CLOSE_LABEL);
    let commands = rig.windows.commands(log);
    assert!(commands.contains(&ViewportCommand::Close), "{commands:?}");
}

#[test]
fn a_window_opens_at_the_pointer_or_beside_the_main_one() {
    let inner = Rect::from_min_size(pos2(110.0, 130.0), vec2(1000.0, 700.0));
    let outer = Rect::from_min_size(pos2(100.0, 100.0), vec2(1020.0, 740.0));
    let pointer = Some(pos2(1200.0, 20.0));
    let cases = [
        (Some((inner, outer)), pointer, Some(pos2(1310.0, 150.0))),
        (Some((inner, outer)), None, Some(pos2(140.0, 140.0))),
        // Wayland.
        (None, pointer, None),
    ];
    for (rects, pointer, wanted) in cases {
        let ctx = egui::Context::default();
        let pass = |ctx: &egui::Context, rects: Option<(Rect, Rect)>| {
            let mut input = egui::RawInput::default();
            let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            info.inner_rect = rects.map(|it| it.0);
            info.outer_rect = rects.map(|it| it.1);
            let output = ctx.run_ui(input, |_| ());
            output.drop_without_applying_deltas();
        };
        pass(&ctx, rects);
        let mut windows = PanelWindows::default();
        let pane = PaneId::Diff;
        windows.open(&ctx, &pane.into(), pointer);
        let builder = |windows: &PanelWindows| {
            let builder = windows.builder(&pane.into(), "Diff", &app_frame());
            builder.expect("it is open")
        };
        let first = builder(&windows);
        assert_eq!(first.position, wanted);
        assert_eq!(first.inner_size, Some(vec2(900.0, 700.0)));
        assert_eq!(first.min_inner_size, Some(vec2(320.0, 240.0)));
        assert_eq!(first.decorations, Some(false));
        assert_eq!(first.app_id.as_deref(), Some("cdmn"));

        // It does not follow the main window.
        let moved = rects.map(|(a, b)| (a.translate(vec2(9.0, 9.0)), b));
        pass(&ctx, moved);
        assert_eq!(builder(&windows), first);
        assert_eq!(windows.panes(), [pane]);
    }
}

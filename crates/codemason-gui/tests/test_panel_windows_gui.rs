//! A tab gets a window of its own, and comes back when that is closed.
//!
//! Every test drives the whole window over a project folder of its own, with
//! the panel windows drawn apart by [`FakeWindows`].

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::diff_view::file_diff;
use codemason_app_core::workflow_editor::{Document, Selection};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::Shell;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, load_dock, save_dock};
use codemason_gui::keys::default_keymap;
use codemason_gui::panel_windows::{PanelWindows, TearOff, viewport_id};
use codemason_gui::panels::diff::CLOSE_DIFF;
use codemason_gui::panels::workflow_editor::{ADD_AGENT, NAME_LABEL, STEPS_LABEL, settings};
use codemason_gui::shell::PROMPT_LABEL;
use codemason_gui::title_bar::CLOSE_LABEL;
use craft_keymap::Platform;
use craft_ui::docking::{Action, Layout, Location, PanelState, Placement, Zone};
use craft_window::policy::{CaptionFamily, Captions, Frame};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, ViewportCommand, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use support::windows::FakeWindows;

/// The panes that can have a window, with the actions that give them one.
const PANES: [(PaneId, &str); 7] = [
    (PaneId::Workflow, "window.workflow"),
    (PaneId::Diff, "window.diff"),
    (PaneId::Context, "window.context"),
    (PaneId::Autofix, "window.autofix"),
    (PaneId::Log, "window.log"),
    (PaneId::Tasks, "window.tasks"),
    (PaneId::Memory, "window.memory"),
];

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// A running window over a project folder of its own.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    windows: FakeWindows,
    dir: tempfile::TempDir,
    _config: support::ScratchGlobalConfig,
}

/// The file with the layout of the window over the project in `dir`.
fn layout_file(dir: &Path) -> PathBuf {
    dir.join("gui-layout.json")
}

/// A window with the sessions sidebar and an open diff, in the default layout.
fn rig() -> Rig {
    rig_with(&default_layout())
}

/// The default layout with the workflow to the right of the transcript.
fn beside() -> Layout<PaneId> {
    let mut layout = default_layout();
    layout
        .apply(Action::Move {
            panel: PaneId::Workflow,
            anchor: PaneId::Messages,
            placement: Placement::Split(Zone::Right),
        })
        .expect("move");
    layout
}

/// [`rig`] with this layout.
fn rig_with(layout: &Layout<PaneId>) -> Rig {
    let dir = crate::scratch_tempdir("panel-windows-");
    save_dock(&layout_file(dir.path()), layout, &HiddenPanes::new()).expect("save layout");
    rig_over(dir, Frame::Native)
}

/// A window over the project and the layout in `dir`.
fn rig_over(dir: tempfile::TempDir, frame: Frame) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let config = support::scratch_global_config("{}");
    let workflows = dir.path().join(".codemason/workflows");
    std::fs::create_dir_all(&workflows).expect("folder");
    let flow = serde_json::json!({
        "version": 1,
        "name": "flow",
        "steps": { "build": { "type": "command", "run": "true" } },
        "links": [],
    });
    std::fs::write(workflows.join("flow.json"), flow.to_string()).expect("write");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.log_window_path = Some(folder.join("log.log"));
        app.sidebar.visible = true;
        app.diff_pane
            .open(vec![file_diff("a.rs", "old\n", "new\n")], 0);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_layout_file(layout_file(dir.path()))
        .with_keymap(default_keymap(Platform::Linux))
        .with_title_bar(frame)
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let windows = FakeWindows::install(&harness.ctx);
    harness.run_steps(5);
    Rig {
        runtime,
        harness,
        windows,
        dir,
        _config: config,
    }
}

impl Rig {
    fn app(&self) -> &App {
        self.harness.state().app()
    }

    fn app_mut(&mut self) -> &mut App {
        self.harness.state_mut().app_mut()
    }

    /// Does with the App what a command would do. Its tasks need the runtime.
    fn act(&mut self, act: impl FnOnce(&mut App)) {
        let _enter = self.runtime.enter();
        act(self.harness.state_mut().app_mut());
    }

    /// Draws some frames. A pane is never in the dock and in a window at once.
    fn steps(&mut self, count: usize) {
        for _ in 0..count {
            self.harness.step();
            for (pane, _) in PANES {
                let is_open = self.windows.open().contains(&viewport_id(pane));
                let is_drawn_in_dock = self.find_tab(pane).is_some();
                assert!(!(is_open && is_drawn_in_dock), "{pane:?} is in both");
            }
        }
    }

    /// Draws frames until `done`.
    fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self.app()) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.steps(1);
        }
        self.steps(5);
    }

    /// Opens the workflow `flow` in the editor.
    fn open_flow(&mut self) {
        self.act(|app| app.edit_workflow("flow".to_string()));
        self.step_until("the workflow is open", |app| {
            app.workflow_editor.document.is_some() && !app.workflow_editor_busy()
        });
    }

    fn document(&self) -> &Document {
        let document = self.app().workflow_editor.document.as_ref();
        document.expect("an open workflow")
    }

    fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.steps(3);
    }

    fn type_text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.steps(3);
    }

    /// Runs the action `id` from the command palette.
    fn run(&mut self, id: &str) {
        let title = codemason_app_core::shortcuts::action(id)
            .unwrap_or_else(|| panic!("no action {id}"))
            .title;
        self.press_with(CTRL, Key::P);
        self.type_text(title);
        let first = self.app().palette_results().remove(0);
        assert_eq!(first.title, title);
        self.press_with(Modifiers::NONE, Key::Enter);
        assert!(self.app().palette.is_none(), "the palette closes");
        self.steps(3);
    }

    fn tear_off(&mut self, pane: PaneId) {
        let ctx = self.harness.ctx.clone();
        let tear = TearOff {
            pane,
            pointer: None,
        };
        {
            let _enter = self.runtime.enter();
            self.harness.state_mut().tear_off(&ctx, tear);
        }
        self.steps(5);
    }

    fn close_window(&mut self, pane: PaneId) {
        self.windows.ask_to_close(viewport_id(pane));
        self.steps(5);
    }

    fn click_in(&mut self, pane: PaneId, label: &str) {
        self.windows.click(viewport_id(pane), label);
        self.steps(3);
    }

    fn type_in(&mut self, pane: PaneId, text: &str) {
        self.windows
            .push(viewport_id(pane), Event::Text(text.into()));
        self.steps(3);
    }

    fn state_of(&self, pane: PaneId) -> PanelState {
        self.harness.state().layout().panel_state(&pane)
    }

    fn is_docked(&self, pane: PaneId) -> bool {
        self.harness.state().layout().contains(&pane)
    }

    fn place_of(&self, pane: PaneId) -> Location<PaneId> {
        let layout = self.harness.state().layout();
        layout.location(&pane).expect("the pane is docked")
    }

    /// The title of the tab of `pane`, if the dock has drawn it.
    fn find_tab(&self, pane: PaneId) -> Option<String> {
        let tabs = self.harness.query_all_by_role(Role::Tab);
        let mut titles = tabs.filter_map(|tab| tab.accesskit_node().label());
        titles.find(|title| {
            let rest = title.strip_prefix(pane.label());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
        })
    }

    /// Closes the program. Its project is left.
    fn quit(self) -> tempfile::TempDir {
        self.dir
    }
}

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
    let before = rig.harness.state().layout().clone();
    for pane in [
        PaneId::Messages,
        PaneId::Prompt,
        PaneId::Sessions,
        PaneId::Queue,
    ] {
        rig.tear_off(pane);
        assert_eq!(rig.windows.open(), [], "{pane:?}");
        assert_eq!(rig.harness.state().layout(), &before, "{pane:?}");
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
    assert_eq!(rig.app().status, "No diff is open");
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
        let torn = [PaneId::Workflow, PaneId::Log];
        let places = torn.map(|pane| rig.place_of(pane));
        for pane in torn {
            rig.tear_off(pane);
        }
        assert_eq!(rig.windows.open().len(), 2);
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
    rig.act(|app| app.workflow_side = WorkflowSide::Run);
    rig.steps(2);
    assert!(rig.app().workflow_pane.shown, "it is in sight");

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
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Workflow)]);
    assert_eq!(description(&rig), format!("{start}dock"));
    rig.click_in(PaneId::Workflow, settings::DESCRIPTION);
    rig.windows
        .push(viewport_id(PaneId::Workflow), press(CTRL, Key::End));
    rig.steps(2);
    rig.type_in(PaneId::Workflow, " window");
    assert_eq!(description(&rig), format!("{start}dock window"));
    assert_eq!(rig.app().session.input, "", "the prompt gets nothing");

    rig.close_window(PaneId::Workflow);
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

/// The description of the open workflow.
fn description(rig: &Rig) -> String {
    rig.document().workflow().description.clone()
}

/// The press of a key.
fn press(modifiers: Modifiers, key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn the_window_of_the_workflow_has_a_keyboard_of_its_own() {
    let workflow = PaneId::Workflow;
    let mut rig = rig();
    rig.run("window.workflow");
    rig.step_until("the workflows are listed", |app| {
        !app.workflow_editor_reading()
    });
    let is_focused = |rig: &Rig| rig.windows.is_focused(viewport_id(workflow), NAME_LABEL);
    assert!(is_focused(&rig), "the window that was opened");
    rig.type_text("a");
    assert_eq!(rig.app().session.input, "a", "the prompt has the main one");

    // What a command opens gets the keyboard of the window that shows it, also
    // when nothing there has it any more.
    rig.windows
        .push(viewport_id(workflow), press(Modifiers::NONE, Key::Escape));
    rig.steps(3);
    assert!(!is_focused(&rig));
    rig.open_flow();
    let list = STEPS_LABEL;
    assert!(rig.windows.is_focused(viewport_id(workflow), list));
    rig.type_text("b");
    assert_eq!(rig.app().session.input, "ab");

    // Going to the transcript is about the main window only.
    rig.press_with(Modifiers::ALT, Key::Num1);
    assert!(rig.windows.is_focused(viewport_id(workflow), list));
    rig.type_text("c");
    assert_eq!(rig.app().session.input, "abc");
    let prompt = rig
        .harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    assert!(prompt.is_focused());
}

#[test]
fn the_focused_sidebar_does_not_take_the_keyboard_of_the_window() {
    let workflow = PaneId::Workflow;
    let mut rig = rig();
    rig.run("window.workflow");
    if !rig.app().sidebar.focused {
        rig.press_with(Modifiers::ALT, Key::S);
    }
    if !rig.app().sidebar.focused {
        rig.press_with(Modifiers::ALT, Key::S);
    }
    assert!(rig.app().sidebar.focused);
    rig.step_until("the workflows are listed", |app| {
        !app.workflow_editor_reading()
    });
    rig.click_in(workflow, NAME_LABEL);
    assert!(rig.windows.is_focused(viewport_id(workflow), NAME_LABEL));
    assert!(rig.app().sidebar.focused);
}

#[test]
fn a_press_in_the_window_changes_the_workflow() {
    let mut rig = rig();
    rig.open_flow();
    rig.run("window.workflow");
    let before = rig.document().workflow().steps.len();
    rig.click_in(PaneId::Workflow, ADD_AGENT);
    assert_eq!(rig.document().workflow().steps.len(), before + 1);
    assert!(matches!(rig.document().selection(), Selection::Step(_)));
}

#[test]
fn escape_ends_a_drag_in_the_window_and_leaves_its_keyboard() {
    let id = viewport_id(PaneId::Workflow);
    let mut rig = rig();
    rig.open_flow();
    rig.run("window.workflow");
    assert!(rig.windows.is_focused(id, STEPS_LABEL));
    let text = rig.document().text().to_string();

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
    assert_eq!(rig.document().text(), text, "the step is where it was");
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
        windows.open(&ctx, TearOff { pane, pointer });
        let builder = |windows: &PanelWindows| {
            let builder = windows.builder(pane, "Diff", &app_frame());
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

//! The whole window over a project folder of its own, with the panel windows
//! drawn apart by [`FakeWindows`].
//!
//! A test file declares it beside its `mod support;`. After every frame the rig
//! checks that no pane is drawn in the dock and in a window at once.

use std::cell::{Ref, RefMut};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_agent::message::Message;
use codemason_app_core::app::{App, SessionView};
use codemason_app_core::diff_view::file_diff;
use codemason_app_core::workflow_editor::Document;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::keys::load_keymap;
use codemason_gui::panel_windows::{TearOff, WindowKey, viewport_id};
use codemason_gui::panels::workflow_editor::NAME_LABEL;
use codemason_gui::{SharedShell, Shell};
use craft_keymap::Platform;
use craft_ui::docking::{Action, Layout, Location, PanelState, Placement, Zone};
use craft_window::policy::Frame;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, ViewportCommand, ViewportId, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use super::support::{self, windows::FakeWindows};

/// The panes that can have a window, with the actions that give them one. The
/// Workflow tab stays, and what it shows gets one: [`Rig::tear_off_workflow`].
pub const PANES: [(PaneId, &str); 8] = [
    (PaneId::Diff, "window.diff"),
    (PaneId::Sessions, "window.sessions"),
    (PaneId::Context, "window.context"),
    (PaneId::Autofix, "window.autofix"),
    (PaneId::Log, "window.log"),
    (PaneId::Tasks, "window.tasks"),
    (PaneId::Memory, "window.memory"),
    (PaneId::SessionMap, "window.session_map"),
];

pub const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// The seconds from one frame of the harness to the next.
pub const STEP: f64 = 0.25;

/// A running window over a project folder of its own.
pub struct Rig {
    runtime: tokio::runtime::Runtime,
    pub harness: Harness<'static, SharedShell>,
    pub windows: FakeWindows,
    pub dir: tempfile::TempDir,
    /// What the agent tells the window arrives here.
    pub agent: tokio::sync::mpsc::UnboundedSender<codemason_agent::event::Event>,
    _config: support::ScratchGlobalConfig,
}

/// The file with the layout of the window over the project in `dir`.
pub fn layout_file(dir: &Path) -> PathBuf {
    dir.join("gui-layout.json")
}

/// A window with the sessions sidebar and an open diff, in the default layout.
pub fn rig() -> Rig {
    rig_with(&default_layout())
}

/// The default layout with the workflow to the right of the transcript.
pub fn beside() -> Layout<PaneId> {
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
pub fn rig_with(layout: &Layout<PaneId>) -> Rig {
    let dir = crate::scratch_tempdir("panel-windows-");
    save_dock(&layout_file(dir.path()), layout, &HiddenPanes::new()).expect("save layout");
    rig_over(dir, Frame::Native)
}

/// A window over the project, the layout and the keys (`keys.json`) in `dir`.
pub fn rig_over(dir: tempfile::TempDir, frame: Frame) -> Rig {
    rig_with_shell(dir, frame, |shell| shell)
}

/// [`rig_over`] with what `finish` does to the shell before its first frame.
pub fn rig_with_shell(
    dir: tempfile::TempDir,
    frame: Frame,
    finish: impl FnOnce(Shell) -> Shell,
) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let config = support::scratch_global_config("{}");
    let workflows = dir.path().join(".codemason/workflows");
    std::fs::create_dir_all(&workflows).expect("folder");
    write_workflow(dir.path(), "flow");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.log_window_path = Some(folder.join("log.log"));
        app.sidebar.visible = true;
        // The sidebar's sweep is due by the real clock, but the frames of a test go
        // by a faster one: until it has run, it would wake the windows every time.
        app.last_request_sweep = Some(Instant::now() + Duration::from_secs(3600));
        app.diff_pane
            .open(vec![file_diff("a.rs", "old\n", "new\n")], 0);
        app
    };
    let (agent, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let (keymap, problems) = load_keymap(Platform::Linux, &dir.path().join("keys.json"));
    assert_eq!(problems, [] as [String; 0]);
    let shell = Shell::new(app)
        .with_layout_file(layout_file(dir.path()))
        .with_keymap(keymap)
        .with_title_bar(frame)
        .with_sources(events, logs, runtime.handle().clone());
    let shell = finish(shell);
    let mut harness = Harness::builder()
        .with_size(vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, shell: &mut SharedShell| shell.update(ui),
            SharedShell::new(shell),
        );
    let windows = FakeWindows::install(&harness.ctx);
    harness.run_steps(5);
    windows.draw_waiting(&harness.ctx, STEP);
    Rig {
        runtime,
        harness,
        windows,
        dir,
        agent,
        _config: config,
    }
}

/// Stores a workflow `name` with one step, `build`, in the project in `dir`.
fn write_workflow(dir: &Path, name: &str) {
    let flow = serde_json::json!({
        "version": 1,
        "name": name,
        "steps": { "build": { "type": "command", "run": "true" } },
        "links": [],
    });
    let file = dir.join(format!(".codemason/workflows/{name}.json"));
    std::fs::write(file, flow.to_string()).expect("write");
}

/// Whether the start screen of the current workflow has its list, which has at least
/// the workflow `flow` of the rig.
///
/// That nothing is being read is not enough. A window starts to read when it opens, but
/// for the main tab only a later pass can do it. Until then the screen is there without a
/// list, and goes away once more while that is read.
fn is_listed(app: &App) -> bool {
    !app.workflow_editor.found.is_empty() && !app.workflow_editor_reading()
}

impl Rig {
    pub fn shell(&self) -> Ref<'_, Shell> {
        self.harness.state().shell().borrow()
    }

    pub fn app(&self) -> Ref<'_, App> {
        Ref::map(self.shell(), Shell::app)
    }

    pub fn app_mut(&mut self) -> RefMut<'_, App> {
        let shell = self.harness.state().shell().borrow_mut();
        RefMut::map(shell, Shell::app_mut)
    }

    /// Does with the App what a command would do. Its tasks need the runtime.
    pub fn act(&mut self, act: impl FnOnce(&mut App)) {
        let _enter = self.runtime.enter();
        act(self.harness.state().shell().borrow_mut().app_mut());
    }

    /// Runs `command` as if it was typed in the prompt of the selected session.
    pub fn command(&mut self, command: &str) {
        let mut shell = self.harness.state().shell().borrow_mut();
        let run = shell.app_mut().execute_slash_command(command);
        self.runtime.block_on(run);
        drop(shell);
        self.steps(5);
    }

    /// Runs `commands` one after the other in the window of the session `id`, as
    /// when its queue goes on, and draws nothing yet.
    pub fn run_in_window(&mut self, id: &str, commands: &[&str]) {
        let mut shell = self.harness.state().shell().borrow_mut();
        let app = shell.app_mut();
        let entered = app.enter_session(id).expect("it has a window");
        for command in commands {
            self.runtime.block_on(app.execute_slash_command(command));
        }
        app.leave_session(entered);
        self.harness.ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// Does what a tab, a menu or a command asks the shell for.
    pub fn ask_shell(&mut self, ask: impl FnOnce(&mut Shell, &egui::Context)) {
        let ctx = self.harness.ctx.clone();
        {
            let _enter = self.runtime.enter();
            ask(&mut self.harness.state().shell().borrow_mut(), &ctx);
        }
        self.steps(5);
    }

    /// Draws some frames. A pane is never in the dock and in a window at once.
    pub fn steps(&mut self, count: usize) {
        for _ in 0..count {
            self.harness.step();
            self.windows.draw_waiting(&self.harness.ctx, STEP);
            for (pane, _) in PANES {
                let is_open = self.windows.open().contains(&viewport_id(pane));
                let is_drawn_in_dock = self.find_tab(pane).is_some();
                assert!(!(is_open && is_drawn_in_dock), "{pane:?} is in both");
            }
        }
    }

    /// Lets a second pass in which the desktop does not draw the main window, as
    /// GNOME does while it is minimized.
    pub fn wait_without_main(&mut self) {
        let shell = self.harness.state().shell();
        for _ in 0..4 {
            self.windows
                .step_without_main(&self.harness.ctx, STEP, |ctx| shell.borrow_mut().logic(ctx));
        }
    }

    /// Lets a second pass in which the desktop draws no window at all, as while all
    /// are minimized. Returns how often the logic of the main window ran.
    pub fn wait_hidden(&mut self) -> usize {
        let shell = self.harness.state().shell();
        let logic = |ctx: &egui::Context| shell.borrow_mut().logic(ctx);
        let steps = 0..4;
        let ran = steps.filter(|_| self.windows.step_hidden(&self.harness.ctx, STEP, logic));
        ran.count()
    }

    /// Draws frames until `done`.
    pub fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(&self.app()) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.steps(1);
        }
        self.steps(5);
    }

    /// Opens the workflow `flow` in the editor. Until the editor has looked up
    /// which file a run would use, it refuses to run the workflow.
    pub fn open_flow(&mut self) {
        self.open_workflow("flow");
    }

    /// Stores a workflow `name` with one step, `build`.
    pub fn write_workflow(&self, name: &str) {
        write_workflow(self.dir.path(), name);
    }

    /// Opens the stored workflow `name` in the editor, as [`Self::open_flow`] does.
    pub fn open_workflow(&mut self, name: &str) {
        self.act(|app| app.edit_workflow(name.to_string()));
        self.step_until("the workflow is open", |app| {
            let looks_up = app
                .edited_workflow_can_run()
                .is_err_and(|why| why.contains("Looking up"));
            app.workflow_editor.document.is_some() && !app.workflow_editor_busy() && !looks_up
        });
    }

    pub fn document(&self) -> Ref<'_, Document> {
        Ref::map(self.app(), |app| {
            let document = app.workflow_editor.document.as_ref();
            document.expect("an open workflow")
        })
    }

    pub fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.steps(3);
    }

    pub fn type_text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.steps(3);
    }

    /// Runs the action `id` from the command palette.
    pub fn run(&mut self, id: &str) {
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

    pub fn tear_off(&mut self, pane: PaneId) {
        let pointer = None;
        self.ask_shell(|shell, ctx| shell.tear_off(ctx, TearOff { pane, pointer }));
    }

    /// Gives the session `id` a window, and returns the window.
    pub fn tear_off_session(&mut self, id: &str) -> WindowKey {
        self.ask_shell(|shell, ctx| shell.tear_off_session(ctx, id, None));
        WindowKey::Session(id.to_string())
    }

    /// Gives what the Workflow tab shows a window, and returns the window. It is asked
    /// for in a frame of the main window: between frames egui would move the focus of
    /// the window that was drawn last.
    pub fn tear_off_workflow(&mut self) -> WindowKey {
        self.run("window.workflow");
        self.last_workflow_window()
    }

    /// The window that a workflow got last.
    pub fn last_workflow_window(&self) -> WindowKey {
        let windows = self.app().workflow_windows();
        WindowKey::Workflow(*windows.last().expect("a workflow has a window"))
    }

    /// Does `act` with the workflow of `window` as the current one.
    pub fn in_workflow<R>(&self, window: &WindowKey, act: impl FnOnce(&mut App) -> R) -> R {
        let WindowKey::Workflow(id) = window else {
            panic!("{window:?} shows no workflow");
        };
        let _enter = self.runtime.enter();
        let mut shell = self.harness.state().shell().borrow_mut();
        let app = shell.app_mut();
        let entered = app.enter_workflow(*id).expect("it has a window");
        let result = act(app);
        app.exit_workflow(entered);
        result
    }

    /// Reads the document that is open in `window`.
    pub fn read_in<R>(&self, window: &WindowKey, read: impl FnOnce(&Document) -> R) -> R {
        self.in_workflow(window, |app| {
            let document = app.workflow_editor.document.as_ref();
            read(document.expect("an open workflow"))
        })
    }

    /// Draws frames until `done` in the workflow of `window`.
    pub fn step_until_in(
        &mut self,
        window: &WindowKey,
        what: &str,
        done: impl Fn(&mut App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.in_workflow(window, &done) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.steps(1);
        }
        self.steps(5);
    }

    /// Waits until the start screen in `window` lists the workflows and shows its field
    /// again. It comes without input ([`is_listed`]).
    pub fn wait_for_list_in(&mut self, window: &WindowKey) {
        let id = viewport_id(window);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.in_workflow(window, |app| is_listed(app))
            || !self.windows.has_role(id, Role::TextInput, NAME_LABEL)
        {
            assert!(Instant::now() < deadline, "never: the workflows are listed");
            std::thread::sleep(Duration::from_millis(5));
            self.steps(1);
        }
        self.steps(5);
    }

    /// Waits until the start screen in the main tab lists the workflows.
    pub fn wait_for_list(&mut self) {
        self.step_until("the workflows are listed", is_listed);
    }

    /// Opens the workflow `flow` in `window`, as its start screen does.
    pub fn open_flow_in(&mut self, window: &WindowKey) {
        self.in_workflow(window, |app| app.edit_workflow("flow".to_string()));
        self.harness.ctx.request_repaint();
        self.step_until_in(window, "the workflow is open", |app| {
            app.workflow_editor.document.is_some() && !app.workflow_editor_busy()
        });
    }

    pub fn close_window(&mut self, window: impl Into<WindowKey>) {
        self.windows.ask_to_close(viewport_id(window));
        self.steps(5);
    }

    /// Drops the files at `paths` on the main window, in one go.
    pub fn drop_on_main(&mut self, paths: &[&Path]) {
        let files = support::windows::dropped(paths);
        self.harness.input_mut().dropped_files.extend(files);
    }

    pub fn click_in(&mut self, window: impl Into<WindowKey>, label: &str) {
        self.windows.click(viewport_id(window), label);
        self.steps(3);
    }

    /// [`Self::click_in`] on the button with this label.
    pub fn click_button_in(&mut self, window: impl Into<WindowKey>, label: &str) {
        self.windows
            .click_role(viewport_id(window), Role::Button, label);
        self.steps(3);
    }

    pub fn type_in(&mut self, window: impl Into<WindowKey>, text: &str) {
        self.windows
            .push(viewport_id(window), Event::Text(text.into()));
        self.steps(3);
    }

    /// Presses `key` in a window, with the text it types.
    pub fn press_in(&mut self, window: impl Into<WindowKey>, modifiers: Modifiers, key: Key) {
        let id = viewport_id(window);
        self.windows.push(id, press(modifiers, key));
        let name = key.symbol_or_name();
        if modifiers.is_none() && name.len() == 1 {
            self.windows.push(id, Event::Text(name.to_lowercase()));
        }
        self.steps(3);
    }

    /// How often window `id` was asked to come to the front since the last call.
    pub fn times_raised(&self, id: ViewportId) -> usize {
        let commands = self.windows.commands(id);
        let focus = commands.iter().filter(|it| **it == ViewportCommand::Focus);
        focus.count()
    }

    pub fn state_of(&self, pane: PaneId) -> PanelState {
        self.shell().layout().panel_state(&pane)
    }

    pub fn is_docked(&self, pane: PaneId) -> bool {
        self.shell().layout().contains(&pane)
    }

    pub fn place_of(&self, pane: PaneId) -> Location<PaneId> {
        let shell = self.shell();
        let place = shell.layout().location(&pane);
        place.expect("the pane is docked")
    }

    /// The title of the tab of `pane`, if the dock has drawn it.
    pub fn find_tab(&self, pane: PaneId) -> Option<String> {
        let tabs = self.harness.query_all_by_role(Role::Tab);
        let mut titles = tabs.filter_map(|tab| tab.accesskit_node().label());
        titles.find(|title| {
            let rest = title.strip_prefix(pane.label());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
        })
    }

    /// Closes the program. Its project is left.
    pub fn quit(self) -> tempfile::TempDir {
        self.dir
    }
}

/// The press of a key.
pub fn press(modifiers: Modifiers, key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Opens a session for each of `names`, each with one message `message of <name>`,
/// and selects the last one.
pub fn open_sessions<const N: usize>(rig: &mut Rig, names: [&str; N]) -> [String; N] {
    let folder = rig.app().cwd_path.clone();
    let ids = names.map(|name| {
        let mut id = String::new();
        rig.act(|app| {
            app.open_new_session_in(folder.clone()).expect("session");
            id = app.session.session_id.clone().expect("id");
            let text = format!("message of {name}");
            app.session.messages = vec![Message::user_text(&id, text)];
        });
        id
    });
    rig.steps(5);
    ids
}

/// Selects the session `id`.
pub fn select(rig: &mut Rig, id: &str) {
    rig.act(|app| app.switch_to_session(id).expect("select"));
    rig.steps(5);
}

/// Changes the open sessions `ids`, and selects the last one.
pub fn change<const N: usize>(
    rig: &mut Rig,
    ids: [&String; N],
    change: impl Fn(&mut SessionView, &str),
) {
    rig.act(|app| {
        for id in ids {
            app.switch_to_session(id).expect("select");
            change(&mut app.session, id);
        }
    });
    rig.steps(5);
}

/// The open session `id`, selected or not.
pub fn view<R>(rig: &Rig, id: &str, read: impl FnOnce(&SessionView) -> R) -> R {
    let app = rig.app();
    let mut views = std::iter::once(&app.session).chain(app.background.iter());
    read(
        views
            .find(|view| view.session_id.as_deref() == Some(id))
            .expect("the session is open"),
    )
}

/// What is typed and not sent in the session `id`.
pub fn draft(rig: &Rig, id: &str) -> String {
    view(rig, id, |view| view.input.clone())
}

/// The session that the main window works on.
pub fn selected(rig: &Rig) -> Option<String> {
    rig.app().session.session_id.clone()
}

/// The middle of the prompt's text field in the main window.
pub fn prompt_center(rig: &Rig) -> egui::Pos2 {
    let ctx = &rig.harness.ctx;
    let field = ctx.read_response(codemason_gui::panels::prompt::prompt_id(ctx));
    field.expect("the prompt is drawn").rect.center()
}

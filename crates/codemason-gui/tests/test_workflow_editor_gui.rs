//! The Editor pane (`codemason_gui::panels::workflow_editor`): changing a
//! workflow by keyboard and mouse, what the pane says, and that nothing typed in
//! it reaches the chat.
//!
//! Every test runs the whole window over real files in a project folder of its
//! own, with an empty user config.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_agent::provider::ProviderRegistry;
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::workflow_editor::{Document, Selection};
use codemason_gui::Shell;
use codemason_gui::bridge::spawn_event_bridge;
use codemason_gui::dialogs;
use codemason_gui::dialogs::workflow_editor as question;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow_editor::settings::{
    ADD_LINK, BLUEPRINT, COMMAND, CONTEXT, GOAL, SHARED_WINDOW, TEAM_MODEL, TIMEOUT,
};
use codemason_gui::panels::workflow_editor::{
    ADD_AGENT, ADD_APPROVAL, ADD_BOX, ADD_CHECK, ADD_COMMAND, ADD_DESKTOP, ADD_TEAM, ARRANGE,
    CREATE, FIT, NAME_LABEL, NO_PROBLEMS, REDO, RUN, SAVE, SETTINGS_LABEL, STEPS_LABEL, UNDO,
    UNSAVED, workflow_editor_ui,
};
use craft_keymap::Platform;
use craft_ui::docking::{Action, Layout, PanelState, Placement, Zone};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

const WINDOW: egui::Vec2 = vec2(1600.0, 1000.0);

/// `Ctrl` as the window reports it on Linux.
pub const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// `build` (a command), which leads to the approval `accept`.
fn flow() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "steps": {
            "accept": { "type": "approval", "message": "Fine?" },
            "build": { "type": "command", "run": "true" },
        },
        "links": [{ "from": "build", "on": "done", "to": "accept" }],
    })
}

/// A running window over a project folder of its own.
pub struct Rig {
    runtime: tokio::runtime::Runtime,
    pub(crate) harness: Harness<'static, Shell>,
    dir: tempfile::TempDir,
    /// What the window reads the agent's events from.
    events: tokio::sync::mpsc::UnboundedSender<codemason_agent::event::Event>,
    _config: support::ScratchGlobalConfig,
}

/// A window with nothing open, over a project with the workflow [`flow`].
pub fn rig() -> Rig {
    rig_on(tokio::runtime::Runtime::new().expect("tokio runtime"))
}

/// [`rig`] with the events of a run led to the window, as in the real app: it
/// then asks for permission for a command, and tells how the run goes on.
pub fn rig_with_events() -> Rig {
    with_events(rig())
}

/// [`rig_with_events`] with these providers instead of the real ones.
pub fn rig_with_providers(providers: ProviderRegistry) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let make_app = || support::make_app_with(providers);
    with_events(rig_of(runtime, &default_layout(), make_app))
}

/// `rig` with the events of the agent led to the window.
fn with_events(rig: Rig) -> Rig {
    let app = rig.app();
    let inside = rig.runtime.enter();
    let bus = app.event_bus.subscribe();
    let (ctx, lag) = (rig.harness.ctx.clone(), Arc::clone(&app.tui_event_lag));
    // It ends with the runtime.
    drop(spawn_event_bridge(bus, ctx, rig.events.clone(), lag));
    drop(inside);
    rig
}

/// [`rig`] with a runtime of the test's own.
fn rig_on(runtime: tokio::runtime::Runtime) -> Rig {
    rig_in(runtime, &default_layout())
}

/// [`rig_on`] with the Workflow tab moved to the right of the transcript, so that
/// both are in sight.
fn rig_beside(runtime: tokio::runtime::Runtime) -> Rig {
    let mut layout = default_layout();
    let beside = Action::Move {
        panel: PaneId::Workflow,
        anchor: PaneId::Messages,
        placement: Placement::Split(Zone::Right),
    };
    layout.apply(beside).expect("move");
    rig_in(runtime, &layout)
}

/// [`rig_on`] with this layout of the window.
fn rig_in(runtime: tokio::runtime::Runtime, layout: &Layout<PaneId>) -> Rig {
    rig_of(runtime, layout, support::make_app)
}

/// [`rig_in`] with this App, which is made with the test's configuration.
fn rig_of(
    runtime: tokio::runtime::Runtime,
    layout: &Layout<PaneId>,
    make_app: impl FnOnce() -> App,
) -> Rig {
    let config = support::scratch_global_config("{}");
    let dir = crate::scratch_tempdir("workflow-editor-");
    // Without it the folder of the checkout around `target/temp` is found.
    std::fs::create_dir_all(dir.path().join(".codemason/workflows")).expect("folder");
    let app = {
        let _enter = runtime.enter();
        let mut app = make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.sidebar.visible = false;
        app
    };
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let layout_file = dir.path().join("gui-layout.json");
    save_dock(&layout_file, layout, &HiddenPanes::new()).expect("save layout");
    let shell = Shell::new(app)
        .with_layout_file(layout_file)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone())
        // It writes into the prompt, if it is ever started.
        .with_external_editor("sed -i s/^/edited/".to_string(), dir.path().to_path_buf());
    let harness = Harness::builder()
        .with_size(WINDOW)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        runtime,
        harness,
        dir,
        events: events_tx,
        _config: config,
    };
    rig.write("flow", &flow().to_string());
    rig.harness.run_steps(5);
    rig
}

/// [`rig`] with the workflow [`flow`] open.
fn open() -> Rig {
    open_with(&flow())
}

/// A runtime that reads and writes one file at a time, so that a test can hold
/// this up.
fn one_file_at_a_time() -> tokio::runtime::Runtime {
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    let runtime = runtime.enable_all().max_blocking_threads(1).build();
    runtime.expect("tokio runtime")
}

/// [`rig_beside`] with the workflow [`flow`] open.
fn open_beside() -> Rig {
    open_in(
        rig_beside(tokio::runtime::Runtime::new().expect("tokio runtime")),
        &flow(),
    )
}

/// [`rig`] with `workflow` open, which is called `flow`.
pub fn open_with(workflow: &Value) -> Rig {
    open_in(rig(), workflow)
}

/// `rig` with `workflow` open, which is called `flow`.
fn open_in(mut rig: Rig, workflow: &Value) -> Rig {
    rig.write("flow", &workflow.to_string());
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.settle();
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(rig.app().workflow_editor.document.is_some());
    rig
}

impl Rig {
    pub(crate) fn app(&self) -> &App {
        self.harness.state().app()
    }

    /// Does with the App what a command would do. Its tasks need the runtime.
    pub(crate) fn act(&mut self, act: impl FnOnce(&mut App)) {
        let _enter = self.runtime.enter();
        act(self.harness.state_mut().app_mut());
    }

    pub(crate) fn app_mut(&mut self) -> &mut App {
        self.harness.state_mut().app_mut()
    }

    pub(crate) fn document(&self) -> &Document {
        let document = self.app().workflow_editor.document.as_ref();
        document.expect("a document is open")
    }

    pub(crate) fn selected(&self) -> &Selection {
        self.document().selection()
    }

    /// The ids of the steps.
    pub(crate) fn steps(&self) -> Vec<&str> {
        let steps = self.document().workflow().steps.keys();
        steps.map(String::as_str).collect()
    }

    fn at(&self, step: &str) -> [f64; 2] {
        self.document().graph().positions[step]
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    pub(crate) fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).expect("write");
    }

    /// Draws frames until `done`.
    pub(crate) fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self.app()) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.step();
    }

    /// Draws frames until the editor has nothing left to do and is still.
    pub(crate) fn settle(&mut self) {
        self.harness.run_steps(2);
        self.step_until("the editor is done", |app| {
            let looks_up = app
                .edited_workflow_can_run()
                .is_err_and(|why| why.contains("Looking up"));
            !app.workflow_editor_busy() && !looks_up
        });
        // The pane has faded in.
        self.harness.run_steps(20);
    }

    pub(crate) fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    pub(crate) fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    pub(crate) fn type_text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    pub(crate) fn node_rect(&self, role: Role, label: &str) -> Rect {
        self.harness.get_by_role_and_label(role, label).rect()
    }

    /// Presses Tab until the control with this role and label has the focus.
    pub(crate) fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..80 {
            let is_reached = self
                .harness
                .query_all_by_role_and_label(role, label)
                .any(|node| node.is_focused());
            if is_reached {
                return;
            }
            self.press(Key::Tab);
        }
        panic!("Tab never reached {label}");
    }

    pub(crate) fn press_at(&mut self, at: Pos2) {
        self.harness.hover_at(at);
        self.harness.drag_at(at);
        self.harness.drop_at(at);
        self.harness.run_steps(3);
    }

    /// Clicks the button with this label.
    pub(crate) fn click(&mut self, label: &str) {
        let at = self.node_rect(Role::Button, label).center();
        self.press_at(at);
    }

    /// The card of a step in the graph.
    fn card(&self, label: &str) -> Rect {
        self.node_rect(Role::Button, label)
    }

    /// Drags from one place to another, without letting go.
    pub(crate) fn drag(&mut self, from: Pos2, to: Pos2) {
        self.harness.hover_at(from);
        self.harness.drag_at(from);
        for part in [0.3, 0.6, 1.0] {
            self.harness.hover_at(from.lerp(to, part));
        }
        self.harness.run_steps(2);
    }

    pub(crate) fn is_shown(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    pub(crate) fn is_disabled(&self, label: &str) -> bool {
        let button = self.harness.get_by_role_and_label(Role::Button, label);
        button.accesskit_node().is_disabled()
    }

    /// Whether the step list has the focus.
    pub(crate) fn list_has_focus(&self) -> bool {
        self.harness
            .get_by_role_and_label(Role::ListBox, STEPS_LABEL)
            .is_focused()
    }

    /// Clicks the row of `build` in the step list, which selects it.
    fn select_build(&mut self) {
        let row = self.node_rect(Role::ListBoxOption, "build, command, ready");
        self.press_at(row.center());
        assert_eq!(self.selected(), &Selection::Step("build".to_string()));
        assert!(self.list_has_focus());
    }

    /// Adds all these presses to the next frame.
    pub(crate) fn push(&mut self, keys: &[(Modifiers, Key)]) {
        for (modifiers, key) in keys {
            for pressed in [true, false] {
                self.harness.input_mut().events.push(Event::Key {
                    key: *key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: *modifiers,
                });
            }
        }
    }

    /// Adds a click to the next frame.
    pub(crate) fn push_click(&mut self, at: Pos2) {
        for pressed in [true, false] {
            self.harness.input_mut().events.push(Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    }

    /// Presses the mouse at `at`, holds it for so many frames of 1/60 s, or not beyond
    /// its own frame, and releases it. The time stands still from then on.
    pub(crate) fn hold_mouse(&mut self, at: Pos2, frames: usize) {
        let mut now = self.harness.ctx.input(|i| i.time) + 2.0;
        let mut step = |rig: &mut Self| {
            now += 1.0 / 60.0;
            rig.harness.input_mut().time = Some(now);
            rig.harness.step();
        };
        let events = |rig: &mut Self, event| rig.harness.input_mut().events.push(event);
        events(self, Event::PointerMoved(at));
        step(self);
        for pressed in [true, false] {
            let button = Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            events(self, button);
            for _ in 0..if pressed { frames } else { 30 } {
                step(self);
            }
        }
    }

    /// Turns the wheel at `at`, down by so many points.
    pub(crate) fn wheel_down_at(&mut self, at: Pos2, by: f32) {
        self.harness.hover_at(at);
        self.harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -by),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        self.harness.run_steps(40);
    }

    /// Puts all these presses in one frame.
    fn press_at_once(&mut self, keys: &[(Modifiers, Key)]) {
        self.push(keys);
        self.harness.run_steps(4);
    }

    /// Checks that the prompt has the keyboard: it takes what is typed, and
    /// Backspace, and the document stays as it is.
    fn assert_typing_reaches_the_prompt(&mut self, after: &str) {
        let before = self.app().session.input.clone();
        let text = self.document().text().to_string();
        self.type_text("hello");
        self.press(Key::Backspace);
        assert_eq!(
            self.app().session.input,
            format!("{before}hell"),
            "after {after}"
        );
        assert_eq!(self.document().text(), text, "after {after}");
    }

    /// Checks that the editor has the keyboard, with the focus on its list.
    fn assert_editor_has_the_keyboard(&mut self, after: &str) {
        let before = self.app().session.input.clone();
        self.type_text("hello");
        assert_eq!(self.app().session.input, before, "after {after}");
        assert!(self.list_has_focus(), "after {after}");
    }

    /// Shows the sessions sidebar with two sessions, and the workflow, which
    /// the new session has covered.
    fn show_sessions(&mut self) {
        for command in ["/session list", "/session new"] {
            let app = self.harness.state_mut().app_mut();
            self.runtime.block_on(app.execute_slash_command(command));
        }
        self.app_mut().sidebar.visible = true;
        self.harness.run_steps(5);
        let tab = self.node_rect(Role::Tab, "Sessions (2)");
        self.press_at(tab.center());
        self.harness.run_steps(5);
        self.press_with(Modifiers::ALT, Key::Num2);
    }

    /// Opens the command palette, looks for `query` and runs the first entry
    /// that is `wanted`.
    fn run_in_palette(&mut self, query: &str, wanted: impl Fn(&str) -> bool) {
        self.press_with(CTRL, Key::P);
        self.type_text(query);
        let entries = self.app().palette_results();
        let at = entries.iter().position(|entry| wanted(&entry.id));
        for _ in 0..at.unwrap_or_else(|| panic!("nothing for {query}")) {
            self.press(Key::ArrowDown);
        }
        self.press(Key::Enter);
        assert!(self.app().palette.is_none(), "the palette closes");
    }

    pub(crate) fn is_unsaved(&self) -> bool {
        self.app().workflow_editor.has_unsaved_changes()
    }
}

// ---------------------------------------------------------------- the document

#[test]
fn build_a_workflow_by_keyboard() {
    let mut rig = rig();
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.type_text("/workflow new demo");
    // The first Enter can belong to the completion of the command.
    for _ in 0..2 {
        if !rig.app().session.input.is_empty() {
            rig.press(Key::Enter);
        }
    }
    rig.step_until("the editor opens", |app| {
        app.workflow_editor.document.is_some()
    });
    rig.settle();
    assert_eq!(rig.steps(), [""; 0]);

    // Escape leaves the prompt, as everywhere in the window.
    rig.press(Key::Escape);
    rig.tab_to(Role::Button, ADD_COMMAND);
    rig.press(Key::Enter);
    rig.tab_to(Role::Button, ADD_APPROVAL);
    rig.press(Key::Space);
    assert_eq!(rig.steps(), ["approval-1", "command-1"]);

    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::End);
    assert_eq!(rig.selected(), &Selection::Step("command-1".to_string()));
    let before = rig.at("command-1");
    rig.press_with(Modifiers::ALT, Key::ArrowDown);
    rig.press_with(Modifiers::ALT, Key::ArrowRight);
    assert_eq!(rig.at("command-1"), [before[0] + 20.0, before[1] + 20.0]);
    assert!(rig.list_has_focus(), "the arrows did not move the focus");

    // Everything about the step: its command, a link and its id.
    rig.tab_to(Role::MultilineTextInput, COMMAND);
    // It does not exist, so the run that is started below does nothing.
    rig.type_text("./no-such-script");
    rig.tab_to(Role::Button, ADD_LINK);
    rig.press(Key::Enter);
    let links = &rig.document().workflow().links;
    assert_eq!(links.len(), 1);
    assert_eq!(
        (&*links[0].from, &*links[0].to),
        ("command-1", "approval-1")
    );
    // `Add link` is not available any more: there is no other step.
    assert!(rig.list_has_focus());
    rig.tab_to(Role::TextInput, "Id");
    rig.press_with(CTRL, Key::A);
    rig.type_text("command-1-test");
    rig.press(Key::Enter);
    assert_eq!(rig.steps(), ["approval-1", "command-1-test"]);

    assert!(rig.is_shown(UNSAVED));
    rig.press_with(CTRL, Key::S);
    rig.settle();
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(!rig.is_shown(UNSAVED));
    let saved = std::fs::read_to_string(rig.path("demo")).expect("saved");
    assert_eq!(saved, rig.document().text());
    assert!(saved.contains("command-1"));
    let saved: Value = serde_json::from_str(&saved).expect("JSON");
    let test = json!({ "type": "command", "run": "./no-such-script" });
    assert_eq!(saved["steps"]["command-1-test"], test);
    let link = json!([{ "from": "command-1-test", "on": "done", "to": "approval-1" }]);
    assert_eq!(saved["links"], link);

    rig.tab_to(Role::Button, RUN);
    rig.press(Key::Enter);
    rig.settle();
    assert!(rig.is_shown(question::START_TITLE));
    rig.press_with(Modifiers::SHIFT, Key::Tab);
    rig.press(Key::Enter);
    rig.step_until("the run starts", |app| app.workflow_pane.shown);
    let runs = rig.app().storage.workflow_runs(10).expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(rig.app().workflow_editor.error, None);
}

#[test]
fn palette_adds_and_selects_a_step() {
    let mut rig = open();
    for (button, id) in [
        (ADD_AGENT, "agent-1"),
        (ADD_COMMAND, "command-1"),
        (ADD_CHECK, "check-1"),
        (ADD_APPROVAL, "approval-1"),
    ] {
        rig.click(button);
        assert_eq!(rig.selected(), &Selection::Step(id.to_string()));
        assert!(rig.is_shown(&format!("Step {id}")), "{id} in the settings");
    }
    assert_eq!(rig.steps().len(), 6);
}

#[test]
fn step_list_selects_the_workflow_and_its_steps() {
    let mut rig = open();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    assert_eq!(rig.selected(), &Selection::Workflow);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));
    rig.press(Key::ArrowDown);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
    rig.press(Key::Home);
    assert_eq!(rig.selected(), &Selection::Workflow);
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
}

#[test]
fn dragging_a_card_is_one_undo_step() {
    let mut rig = open();
    assert_eq!(rig.selected(), &Selection::Workflow);
    let text = rig.document().text().to_string();
    let before = rig.at("accept");
    let from = rig.card("accept, approval, ready").center();
    let to = from + vec2(30.0, 40.0);
    rig.drag(from, to);
    assert_eq!(rig.document().text(), text, "nothing before the release");
    rig.harness.drop_at(to);
    rig.harness.run_steps(3);
    assert_ne!(rig.at("accept"), before);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));

    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.document().text(), text);
    assert!(!rig.document().can_undo(), "it was one step");
}

#[test]
fn dragging_an_exit_to_a_card_links_them() {
    let mut rig = open();
    let accept = rig.card("accept, approval, ready").center();
    rig.press_at(accept);
    let exit = rig.harness.get_by_label("rejected, exit").rect().center();
    let build = rig.card("build, command, ready").center();
    rig.drag(exit, build);
    rig.harness.drop_at(build);
    rig.harness.run_steps(3);
    let links = &rig.document().workflow().links;
    assert_eq!(links.len(), 2);
    assert_eq!(
        (links[1].from.as_str(), links[1].to.as_str()),
        ("accept", "build")
    );

    // The same link again is refused, in words.
    let exit = rig.harness.get_by_label("rejected, exit").rect().center();
    let build = rig.card("build, command, ready").center();
    rig.drag(exit, build);
    rig.harness.drop_at(build);
    rig.harness.run_steps(3);
    assert_eq!(rig.document().workflow().links.len(), 2);
    let refused = rig.app().workflow_editor.refused.clone().expect("a reason");
    assert!(rig.is_shown(&refused), "{refused}");
}

#[test]
fn delete_removes_the_selected_step_or_link() {
    let mut rig = open();
    // The link runs level between the two cards.
    let (build, accept) = (
        rig.card("build, command, ready"),
        rig.card("accept, approval, ready"),
    );
    let on_link = build.right_center().lerp(accept.left_center(), 0.25);
    rig.press_at(on_link);
    assert!(
        matches!(rig.selected(), Selection::Link(_)),
        "{:?}",
        rig.selected()
    );
    rig.press(Key::Delete);
    assert_eq!(rig.document().workflow().links, []);
    assert_eq!(rig.steps(), ["accept", "build"]);

    // From the canvas, with the card itself focused by keyboard.
    rig.tab_to(Role::Button, "accept, approval, ready");
    rig.press(Key::Enter);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));
    rig.press(Key::Delete);
    assert_eq!(rig.steps(), ["build"]);
    assert!(
        rig.app().workflow_editor.question.is_none(),
        "it asks nothing"
    );
    assert!(rig.list_has_focus(), "the pane keeps the keyboard");
    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.steps(), ["accept", "build"]);

    // The workflow itself cannot be deleted.
    rig.press(Key::Home);
    let text = rig.document().text().to_string();
    rig.press(Key::Delete);
    assert_eq!(rig.document().text(), text);
}

#[test]
fn delete_in_a_text_field_does_not() {
    let mut rig = open();
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.type_text("ab");
    rig.press(Key::Backspace);
    rig.press(Key::Home);
    rig.press(Key::Delete);
    assert_eq!(rig.app().session.input, "");
    assert_eq!(rig.steps(), ["accept", "build"]);

    // Nor on a button, which is not a step.
    rig.tab_to(Role::Button, FIT);
    rig.press(Key::Delete);
    assert_eq!(rig.steps(), ["accept", "build"]);
}

#[test]
fn undo_and_redo_keys_and_buttons() {
    let mut rig = open();
    let text = rig.document().text().to_string();
    assert!(rig.is_disabled(UNDO) && rig.is_disabled(REDO));
    rig.click(ADD_COMMAND);
    let added = rig.document().text().to_string();
    let shift = Modifiers {
        shift: true,
        ..CTRL
    };
    for redo in [(shift, Key::Z), (CTRL, Key::Y)] {
        rig.press_with(CTRL, Key::Z);
        assert_eq!(rig.document().text(), text);
        rig.press_with(redo.0, redo.1);
        assert_eq!(rig.document().text(), added);
    }
    rig.click(UNDO);
    assert_eq!(rig.document().text(), text);
    assert!(rig.is_disabled(UNDO));
    rig.click(REDO);
    assert_eq!(rig.document().text(), added);

    // In the prompt the keys are the prompt's.
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.press_with(CTRL, Key::Z);
    rig.press_with(CTRL, Key::S);
    rig.harness.run_steps(5);
    assert_eq!(rig.document().text(), added);
    assert!(rig.is_unsaved());

    // There they still take back and bring back what was typed.
    for redo in [(shift, Key::Z), (CTRL, Key::Y)] {
        rig.app_mut().session.input.clear();
        rig.harness.run_steps(2);
        rig.type_text("typed");
        rig.press_with(CTRL, Key::Z);
        assert_ne!(rig.app().session.input, "typed");
        rig.press_with(redo.0, redo.1);
        assert_eq!(rig.app().session.input, "typed", "{redo:?}");
        assert_eq!(rig.document().text(), added);
    }
}

#[test]
fn problems_show_on_the_step_and_in_the_count() {
    let mut workflow = flow();
    workflow["steps"]["build"]["run"] = json!("");
    workflow["steps"]["accept"] = json!({ "type": "agent", "role": "nobody", "prompt": "Go" });
    let mut rig = open_with(&workflow);
    assert!(rig.is_shown("1 error, 1 warning"));
    for (role, step) in [
        (Role::Button, "accept, agent, 1 error"),
        (Role::ListBoxOption, "accept, agent, 1 error"),
        (Role::Button, "build, command, 1 warning"),
        (Role::ListBoxOption, "build, command, 1 warning"),
    ] {
        rig.harness.get_by_role_and_label(role, step);
    }
    // Why Run is unavailable can be read without a mouse.
    assert!(rig.is_disabled(RUN) && !rig.is_disabled(SAVE));
    let why = rig.app().edited_workflow_can_run().expect_err("an error");
    assert!(
        rig.is_shown(&format!("Run is not available: {why}")),
        "{why}"
    );

    // A problem of the workflow itself is on its own row.
    let mut wrong_name = flow();
    wrong_name["name"] = json!("other");
    rig = {
        drop(rig);
        open_with(&wrong_name)
    };
    let row = "Workflow flow, 1 error";
    rig.harness.get_by_role_and_label(Role::ListBoxOption, row);
    drop(rig);
    let rig = open();
    assert!(rig.is_shown(NO_PROBLEMS));
    assert!(
        !rig.is_disabled(RUN),
        "{:?}",
        rig.app().edited_workflow_can_run()
    );
}

#[test]
fn arrange_and_fit() {
    let mut workflow = flow();
    workflow["layout"] = json!({ "build": [0, 0], "accept": [3000, 2000] });
    let mut rig = open_with(&workflow);
    let first = rig.card("build, command, ready");
    let distance = |rig: &Rig| {
        let accept = rig.card("accept, approval, ready").center();
        accept - rig.card("build, command, ready").center()
    };
    let far = distance(&rig);
    // Pan the graph away, and back.
    let empty = first.right_top() + vec2(60.0, 0.0);
    rig.drag(empty, empty + vec2(40.0, 60.0));
    rig.harness.drop_at(empty + vec2(40.0, 60.0));
    rig.harness.run_steps(3);
    assert_ne!(rig.card("build, command, ready"), first);
    rig.click(FIT);
    let now = rig.card("build, command, ready");
    assert!((now.min - first.min).length() < 0.5, "{now} {first}");

    rig.click(ARRANGE);
    assert!(rig.document().workflow().layout.is_empty());
    let near = distance(&rig);
    assert_ne!(near, far);
    // The cards have their full size again, in view.
    assert!(rig.card("build, command, ready").width() > 1.5 * first.width());
}

#[test]
fn a_key_moves_the_card_and_keeps_it_in_view() {
    let mut rig = open();
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    let graph = Rect::everything_right_of(row.right());
    let settings = rig.harness.get_by_label(SETTINGS_LABEL).rect();
    for _ in 0..40 {
        rig.press_with(Modifiers::ALT, Key::ArrowRight);
    }
    let card = rig.card("build, command, ready");
    assert!(graph.contains_rect(card), "{card}");
    assert!(card.right() < settings.left(), "{card} {settings}");
}

#[test]
fn a_held_key_moves_the_card_in_one_undo_step() {
    let mut rig = open();
    rig.select_build();
    let text = rig.document().text().to_string();
    let before = rig.at("build");
    for repeat in [false, true, true, true, true] {
        rig.harness.event(Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::ALT,
        });
        rig.harness.run_steps(2);
    }
    assert_eq!(rig.at("build"), [before[0] + 100.0, before[1]]);
    rig.press_with(Modifiers::ALT, Key::ArrowDown);
    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.at("build"), [before[0] + 100.0, before[1]]);
    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.document().text(), text);
}

#[test]
fn the_row_of_the_workflow_is_not_a_step() {
    let rig = open();
    let row = |label| rig.node_rect(Role::ListBoxOption, label);
    let workflow = row("Workflow flow, ready");
    let (first, second) = (row("accept, approval, ready"), row("build, command, ready"));
    let between = first.top() - workflow.bottom();
    assert!(between > second.top() - first.bottom(), "{between}");
    // The list has room for the line as well, so that no row is cut.
    let list = rig.node_rect(Role::ListBox, STEPS_LABEL);
    assert!(list.contains_rect(second), "{list} {second}");
}

// ----------------------------------------------------------------- the screens

#[test]
fn start_screen_lists_workflows_and_makes_a_new_one() {
    let mut rig = rig();
    rig.write("broken", "{ not json");
    rig.act(App::open_workflow_editor);
    rig.settle();
    rig.harness.get_by_role_and_label(Role::ListItem, "flow");
    assert!(rig.is_disabled(CREATE));
    let unreadable = rig.app().workflow_editor.unreadable.clone();
    assert_eq!(unreadable.len(), 1, "{unreadable:?}");
    assert!(unreadable[0].contains("broken.json"));
    assert!(rig.is_shown(&unreadable[0]));

    // A name that is not valid is refused, and stays to be corrected.
    rig.tab_to(Role::TextInput, NAME_LABEL);
    rig.type_text("Not Valid");
    rig.press(Key::Enter);
    rig.settle();
    let error = rig.app().workflow_editor.error.clone().expect("an error");
    assert!(rig.is_shown(&error), "{error}");
    let field = rig
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_LABEL);
    assert_eq!(field.value().as_deref(), Some("Not Valid"));
    assert!(field.is_focused(), "it can be corrected at once");

    rig.press_with(CTRL, Key::A);
    rig.type_text("fresh");
    rig.press(Key::Enter);
    rig.settle();
    assert_eq!(rig.document().file().name, "fresh");
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(
        !rig.path("fresh").exists(),
        "nothing is written before Save"
    );
    assert!(rig.list_has_focus());
}

#[test]
fn the_name_field_has_its_own_undo() {
    let mut rig = rig();
    rig.act(App::open_workflow_editor);
    rig.settle();
    rig.tab_to(Role::TextInput, NAME_LABEL);
    let name = |rig: &Rig| {
        let field = rig
            .harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL);
        assert!(field.is_focused());
        field.value().unwrap_or_default()
    };
    let shift = Modifiers {
        shift: true,
        ..CTRL
    };
    for redo in [(shift, Key::Z), (CTRL, Key::Y)] {
        rig.press_with(CTRL, Key::A);
        rig.press(Key::Delete);
        rig.type_text("fresh");
        rig.press_with(CTRL, Key::Z);
        assert_ne!(name(&rig), "fresh", "{redo:?}");
        rig.press_with(redo.0, redo.1);
        assert_eq!(name(&rig), "fresh", "{redo:?}");
    }
}

#[test]
fn start_screen_opens_a_workflow() {
    let mut rig = rig();
    rig.act(App::open_workflow_editor);
    rig.settle();
    rig.tab_to(Role::ListItem, "flow");
    rig.press(Key::Enter);
    rig.settle();
    assert_eq!(rig.document().file().name, "flow");
    assert!(rig.list_has_focus());
}

#[test]
fn error_screen_names_the_file() {
    let mut rig = rig();
    rig.write("broken", "{ not json");
    rig.act(|app| app.edit_workflow("broken".to_string()));
    rig.settle();
    let error = rig.app().workflow_editor.error.clone().expect("an error");
    assert!(error.contains("broken.json"), "{error}");
    rig.harness.get_by_role_and_label(Role::Alert, &error);
    // Another one can be opened from here.
    rig.harness.get_by_role_and_label(Role::ListItem, "flow");
}

#[test]
fn nothing_can_be_changed_while_a_question_is_open() {
    let mut rig = open();
    rig.click(ADD_COMMAND);
    let text = rig.document().text().to_string();
    for quit in [false, true] {
        if quit {
            rig.app_mut().quit_confirm_open = true;
        } else {
            rig.act(App::close_workflow_editor);
            assert!(matches!(
                rig.app().workflow_editor.question,
                Some(Question::Unsaved(_))
            ));
        }
        rig.harness.run_steps(3);
        let title = if quit {
            dialogs::confirm::QUIT_CONFIRM_TITLE
        } else {
            question::UNSAVED_TITLE
        };
        let is_asked = |rig: &Rig| {
            let mut dialogs = rig.harness.query_all_by_role_and_label(Role::Dialog, title);
            dialogs.next().is_some()
        };
        assert!(is_asked(&rig));
        for button in [ADD_AGENT, UNDO, "Id", ARRANGE] {
            let control = rig.harness.get_by_label(button);
            assert!(control.accesskit_node().is_disabled(), "{button}");
        }
        // The question has a button of this name too.
        let saves = rig
            .harness
            .get_all_by_role_and_label(Role::Button, SAVE)
            .filter(|save| save.accesskit_node().is_disabled());
        assert_eq!(saves.count(), 1);
        rig.press_with(CTRL, Key::Z);
        rig.press_with(CTRL, Key::S);
        rig.press(Key::Delete);
        rig.press_with(Modifiers::ALT, Key::ArrowDown);
        rig.type_text("x");
        assert_eq!(rig.document().text(), text);
        assert!(!rig.path("demo").exists() && rig.is_unsaved());
        assert_eq!(rig.app().session.input, "");
        if quit {
            rig.app_mut().quit_confirm_open = false;
        } else {
            rig.act(|app| app.answer_workflow_question(Answer::Cancel));
        }
        rig.harness.run_steps(3);
        assert!(!is_asked(&rig));
        assert!(rig.list_has_focus(), "the pane has the keyboard again");
    }
}

// ---------------------------------------------------------------- the keyboard

#[test]
fn no_key_reaches_the_prompt() {
    let mut rig = open();
    // Its places in the pane: a card, the canvas, a button of the palette, the
    // step list, the empty part under the settings.
    let card = rig.card("accept, approval, ready");
    let settings = rig.harness.get_by_label(SETTINGS_LABEL).rect();
    let places = [
        ("card", card.center()),
        ("canvas", card.center_bottom() + vec2(0.0, 120.0)),
        ("button", rig.node_rect(Role::Button, ADD_AGENT).center()),
        (
            "list",
            rig.node_rect(Role::ListBoxOption, "build, command, ready")
                .center(),
        ),
        ("settings", settings.center_bottom() + vec2(0.0, 200.0)),
        ("disabled", rig.node_rect(Role::Button, REDO).center()),
    ];
    for (what, at) in places {
        // From the prompt, which had the keyboard.
        rig.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        rig.harness.run_steps(2);
        // The first key comes in the frame right after the click.
        rig.harness.hover_at(at);
        rig.harness.drag_at(at);
        rig.harness.drop_at(at);
        rig.harness.event(Event::Text("a".into()));
        rig.harness.event(Event::Paste("pasted".into()));
        rig.harness.run_steps(3);
        rig.type_text("later");
        rig.press(Key::Space);
        assert_eq!(rig.app().session.input, "", "after a press on: {what}");
    }

    // An Enter does not send the draft.
    rig.app_mut().session.input = "/help".to_string();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::Enter);
    assert_eq!(rig.app().session.input, "/help");
    assert!(rig.app().session.messages.is_empty());

    // The prompt is one click away.
    let prompt = rig.node_rect(Role::MultilineTextInput, PROMPT_LABEL);
    rig.press_at(prompt.center());
    rig.app_mut().session.input.clear();
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "hello");
}

#[test]
fn leaving_the_pane_gives_the_keyboard_up() {
    let mut rig = open();
    rig.click(ADD_AGENT);
    assert!(rig.list_has_focus());
    rig.press(Key::Escape);
    assert!(!rig.list_has_focus());
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "hello");

    // A tab that was covered and comes back by itself does not claim it.
    rig.click(ADD_AGENT);
    assert!(rig.list_has_focus());
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.harness.run_steps(20);
    assert!(!rig.is_shown(STEPS_LABEL));
    rig.app_mut().workflow_editor.raise = true;
    rig.harness.run_steps(20);
    assert!(rig.is_shown(STEPS_LABEL));
    rig.type_text(" again");
    assert!(rig.app().session.input.contains("again"));
}

#[test]
fn a_click_elsewhere_gives_the_keyboard_up() {
    let transcript = |rig: &Rig| rig.node_rect(Role::Log, "Messages").center();
    let other_tab = |rig: &Rig| rig.node_rect(Role::Tab, "Log").center();
    let session = |rig: &Rig| {
        let mut buttons = rig.harness.query_all_by_role(Role::Button);
        let row = buttons.rfind(|button| {
            let label = button.accesskit_node().label().unwrap_or_default();
            label.starts_with("untitled")
        });
        row.expect("a session").rect().center()
    };
    // Between the title and the buttons of the window.
    let empty = |_: &Rig| Pos2::new(1000.0, 30.0);
    let places: [(&str, &dyn Fn(&Rig) -> Pos2); 4] = [
        ("the transcript", &transcript),
        ("another tab", &other_tab),
        ("a session", &session),
        ("an empty place", &empty),
    ];
    for (what, place) in places {
        let mut rig = open_beside();
        rig.show_sessions();
        for from_card in [false, true] {
            rig.select_build();
            if from_card {
                rig.tab_to(Role::Button, "build, command, ready");
            }
            let at = place(&rig);
            rig.press_at(at);
            rig.assert_typing_reaches_the_prompt(what);
            rig.app_mut().session.input.clear();
        }
    }
}

#[test]
fn a_key_typed_right_after_a_click_elsewhere_goes_to_the_prompt() {
    let mut rig = open_beside();
    rig.select_build();
    let at = rig.node_rect(Role::Log, "Messages").center();
    rig.harness.hover_at(at);
    rig.harness.drag_at(at);
    // The button is still down.
    rig.harness.run_steps(2);
    rig.press(Key::Backspace);
    rig.type_text("a");
    rig.harness.drop_at(at);
    rig.harness.run_steps(3);
    assert_eq!(rig.steps(), ["accept", "build"]);
    assert_eq!(rig.app().session.input, "a");
}

#[test]
fn tab_out_of_the_pane_gives_the_keyboard_up() {
    for shift in [false, true] {
        let mut rig = open_beside();
        rig.select_build();
        let modifiers = Modifiers {
            shift,
            ..Modifiers::NONE
        };
        let pane = Rect::everything_right_of(rig.node_rect(Role::Tab, "Workflow").left());
        let is_outside = |rig: &Rig| {
            let focused = rig.harness.ctx.memory(|m| m.focused());
            let widget = focused.and_then(|id| rig.harness.ctx.read_response(id));
            // The cards have a layer of their own.
            widget.is_some_and(|widget| {
                widget.layer_id == egui::LayerId::background()
                    && (!pane.contains_rect(widget.rect) || widget.rect.top() < 180.0)
            })
        };
        for _ in 0..40 {
            if is_outside(&rig) {
                break;
            }
            rig.press_with(modifiers, Key::Tab);
        }
        assert!(is_outside(&rig), "Tab leaves the pane, shift: {shift}");
        rig.assert_typing_reaches_the_prompt("Tab");
    }
}

#[test]
fn the_sessions_sidebar_gives_the_keyboard_to_the_prompt() {
    for leave in ["row", "Escape"] {
        let mut rig = open();
        rig.show_sessions();
        rig.select_build();
        rig.press_with(Modifiers::ALT, Key::S);
        assert!(rig.app().sidebar.focused, "Alt+S goes to the sidebar");
        let steps = rig.document().text().to_string();
        rig.press(Key::Delete);
        assert_eq!(rig.document().text(), steps, "it has the keyboard");
        if leave == "Escape" {
            rig.press(Key::Escape);
        } else {
            // Past New session, Search, Pinned and the name of the project.
            for _ in 0..4 {
                rig.press(Key::ArrowDown);
            }
            rig.press(Key::Enter);
        }
        assert!(!rig.app().sidebar.focused, "{leave}");
        if leave == "Escape" {
            assert!(!rig.list_has_focus(), "{leave}");
        } else {
            let list = &rig.harness;
            let list = list.query_by_role_and_label(Role::ListBox, STEPS_LABEL);
            assert!(list.is_none(), "the transcript covers it");
        }
        rig.assert_typing_reaches_the_prompt(leave);
    }
}

#[test]
fn a_command_that_fills_the_prompt_gets_the_keyboard() {
    let mut rig = open();
    rig.select_build();
    rig.run_in_palette("/theme", |id| id == "slash:theme");
    assert_eq!(rig.app().session.input, "/theme ");
    rig.assert_typing_reaches_the_prompt("a command with arguments");
    assert_eq!(rig.app().session.input, "/theme hell");
}

#[test]
fn a_dialog_that_focuses_the_prompt_as_it_closes_gives_it_the_keyboard() {
    let palette = palette("document-light");
    let app = open_document();
    // The window's prompt cannot be used while a dialog is open, and egui drops
    // a focus that such a field gets, so this one stands in for it.
    let mut harness = Harness::builder()
        .with_size(vec2(600.0, 800.0))
        .build_ui_state(
            move |ui, app: &mut App| {
                let label = ui.label("Prompt");
                let prompt = codemason_gui::panels::prompt::prompt_id(ui.ctx());
                ui.add(egui::TextEdit::singleline(&mut String::new()).id(prompt))
                    .labelled_by(label.id);
                workflow_editor_ui(ui, app, &palette);
            },
            app,
        );
    let prompt = codemason_gui::panels::prompt::prompt_id(&harness.ctx);
    let focused = |harness: &Harness<'_, App>| harness.ctx.memory(|m| m.focused());
    harness.run_steps(3);
    for leads_to_prompt in [false, true] {
        let list = harness.get_by_role_and_label(Role::ListBox, STEPS_LABEL);
        list.focus();
        harness.run_steps(3);
        let of_list = focused(&harness);
        assert!(of_list.is_some() && of_list != Some(prompt));
        harness.state_mut().quit_confirm_open = true;
        harness.run_steps(3);
        harness.state_mut().quit_confirm_open = false;
        if leads_to_prompt {
            harness.ctx.memory_mut(|m| m.request_focus(prompt));
        }
        harness.run_steps(3);
        let expected = if leads_to_prompt {
            Some(prompt)
        } else {
            of_list
        };
        assert_eq!(focused(&harness), expected, "{leads_to_prompt}");
    }
}

#[test]
fn going_to_another_session_gives_the_keyboard_up() {
    let mut rig = open();
    rig.show_sessions();
    rig.select_build();
    let here = rig.app().session.session_id.clone();
    rig.run_in_palette("Session:", |id| {
        let session = id.strip_prefix("session:");
        session.is_some() && session != here.as_deref()
    });
    assert_ne!(rig.app().session.session_id, here);
    rig.assert_typing_reaches_the_prompt("another session");
}

#[test]
fn a_dialog_that_changes_nothing_gives_the_keyboard_back() {
    let mut rig = open();
    rig.app_mut().session.input = "a draft".to_string();
    for from in ["list", "button", "card"] {
        rig.select_build();
        match from {
            "list" => {}
            "button" => rig.tab_to(Role::Button, FIT),
            _ => rig.tab_to(Role::Button, "accept, approval, ready"),
        }
        let text = rig.document().text().to_string();
        rig.press_with(CTRL, Key::P);
        assert!(rig.app().palette.is_some());
        rig.type_text("mod");
        rig.press(Key::Delete);
        rig.press(Key::Escape);
        assert!(rig.app().palette.is_none());
        rig.assert_editor_has_the_keyboard("the palette");

        rig.app_mut().quit_confirm_open = true;
        rig.harness.run_steps(3);
        rig.press(Key::Escape);
        assert!(!rig.app().quit_confirm_open);
        rig.assert_editor_has_the_keyboard("the quit question");

        dialogs::about::open(&rig.harness.ctx);
        rig.harness.run_steps(3);
        rig.press(Key::Escape);
        assert!(!dialogs::about::is_open(&rig.harness.ctx));
        rig.assert_editor_has_the_keyboard("an overlay");
        assert_eq!(rig.document().text(), text);
    }
    assert_eq!(rig.app().session.input, "a draft");
}

#[test]
fn a_dialog_opened_by_a_click_gives_the_keyboard_to_the_prompt() {
    let mut rig = open();
    rig.select_build();
    // A press outside the pane is what opens it.
    let at = rig.node_rect(Role::Button, "Details").center();
    rig.press_at(at);
    rig.press(Key::Escape);
    rig.assert_typing_reaches_the_prompt("the details of the status bar");
}

/// What the window asked the desktop to paste in the last frame.
fn asks_to_paste(rig: &Rig) -> bool {
    let output = &rig.harness.output().viewport_output;
    let mut commands = output.values().flat_map(|output| &output.commands);
    commands.any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
}

/// One of the places in the pane that can have the keyboard.
fn go_to(rig: &mut Rig, place: &str) {
    match place {
        "list" => rig.select_build(),
        "button" => rig.tab_to(Role::Button, FIT),
        "card" => rig.tab_to(Role::Button, "build, command, ready"),
        _ => {
            rig.tab_to(Role::TextInput, NAME_LABEL);
            // Enter does not open a workflow of this name.
            rig.type_text("Not Valid");
        }
    }
}

#[test]
fn no_chord_edits_the_prompt_or_its_attachments() {
    let shift = Modifiers::SHIFT;
    let ctrl_alt = Modifiers { alt: true, ..CTRL };
    let keys = [Key::Enter, Key::Backspace, Key::Delete, Key::ArrowUp];
    let letters = [Key::V, Key::X, Key::W, Key::K, Key::U, Key::H, Key::J];
    let mut presses = Vec::new();
    for key in keys.into_iter().chain(letters) {
        for modifiers in [Modifiers::NONE, Modifiers::ALT, shift, CTRL, ctrl_alt] {
            presses.push((modifiers, key));
        }
    }
    for place in ["list", "button", "card", "field"] {
        let mut rig = if place == "field" { rig() } else { open() };
        rig.act(App::open_workflow_editor);
        rig.settle();
        let app = rig.app_mut();
        app.input_history = vec!["earlier".to_string()];
        app.session.input = "a draft".to_string();
        app.session.input_cursor = 7;
        app.session.kb_select_anchor = Some(2);
        // What Alt+V would attach.
        let _clipboard =
            codemason_app_core::clipboard::ClipboardTestOverrideGuard::with_image("text", 2, 2);
        let check = |rig: &mut Rig, what: &str| {
            assert!(!asks_to_paste(rig), "{what} from the {place}");
            rig.harness.run_steps(2);
            let session = &rig.app().session;
            assert_eq!(session.input, "a draft", "{what} from the {place}");
            assert!(
                session.pending_attachments.is_empty(),
                "{what} from the {place}"
            );
            assert!(session.messages.is_empty(), "{what} from the {place}");
        };
        for (modifiers, key) in &presses {
            // The step may be gone, or the text field left with Enter.
            if place != "field" && rig.steps().len() < 2 {
                rig.press_with(CTRL, Key::Z);
            }
            go_to(&mut rig, place);
            rig.harness.key_press_modifiers(*modifiers, *key);
            rig.harness.step();
            check(&mut rig, &format!("{modifiers:?} {key:?}"));
        }
        // The window gets Ctrl+X as an event of its own.
        go_to(&mut rig, place);
        rig.harness.event_modifiers(Event::Cut, CTRL);
        rig.harness.step();
        check(&mut rig, "Cut");
        // An action without a key, after the leader.
        go_to(&mut rig, place);
        rig.press_with(CTRL, Key::G);
        rig.harness.key_press(Key::E);
        rig.harness.step();
        assert!(!rig.app().is_input_locked(), "the external editor");
        std::thread::sleep(Duration::from_millis(100));
        check(&mut rig, "the external editor");
    }
}

#[test]
fn the_shortcuts_of_the_window_work_in_the_pane() {
    let mut rig = open();
    for place in ["list", "button", "card"] {
        go_to(&mut rig, place);
        let shown = rig.app().show_log;
        rig.press_with(Modifiers::ALT, Key::L);
        assert_eq!(rig.app().show_log, !shown, "Alt+L from the {place}");
        rig.press_with(Modifiers::ALT, Key::L);
        rig.press_with(CTRL, Key::P);
        assert!(rig.app().palette.is_some(), "Ctrl+P from the {place}");
        rig.press(Key::Escape);
    }
    // Ctrl+X stops a turn, which is no edit.
    let stopped = Arc::new(AtomicBool::new(false));
    let app = rig.app_mut();
    app.session.is_processing = true;
    app.session.cancel_flag = Some(Arc::clone(&stopped));
    go_to(&mut rig, "list");
    rig.harness.event_modifiers(Event::Cut, CTRL);
    rig.harness.run_steps(2);
    assert!(stopped.load(Ordering::Relaxed));
}

#[test]
fn a_card_that_gets_the_focus_is_the_selected_step() {
    let mut rig = open();
    rig.select_build();
    rig.tab_to(Role::Button, "accept, approval, ready");
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));
    let (build, accept) = (rig.at("build"), rig.at("accept"));
    rig.press_with(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(rig.at("build"), build);
    assert_eq!(rig.at("accept"), [accept[0], accept[1] + 20.0]);
    rig.press(Key::Delete);
    assert_eq!(rig.steps(), ["build"]);
}

#[test]
fn keys_of_one_frame_act_in_their_order() {
    const NONE: Modifiers = Modifiers::NONE;
    let nudge = (Modifiers::ALT, Key::ArrowRight);
    let (up, down, tab, delete) = (
        (NONE, Key::ArrowUp),
        (NONE, Key::ArrowDown),
        (NONE, Key::Tab),
        (NONE, Key::Delete),
    );
    // Where the list is, what is pressed at once there, and what is left and
    // selected then. `build` is the row below `accept`.
    let step = |id: &str| Selection::Step(id.to_string());
    let both = vec!["accept", "build"];
    let cases = [
        (
            "accept",
            vec![down, delete],
            vec!["accept"],
            Selection::Workflow,
        ),
        // The workflow is selected in between, and nothing is above that.
        (
            "build",
            vec![delete, up],
            vec!["accept"],
            Selection::Workflow,
        ),
        (
            "accept",
            vec![nudge, down, nudge, nudge],
            both,
            step("build"),
        ),
    ];
    for (start, keys, left, selected) in cases {
        let mut rig = open();
        rig.select_build();
        if start == "accept" {
            rig.press(Key::ArrowUp);
        }
        assert_eq!(rig.selected(), &step(start));
        let before = [rig.at("accept"), rig.at("build")];
        rig.press_at_once(&keys);
        assert_eq!(rig.steps(), left, "{keys:?}");
        assert_eq!(rig.selected(), &selected, "{keys:?}");
        if left.len() == 2 {
            assert_eq!(rig.at("accept"), [before[0][0] + 20.0, before[0][1]]);
            assert_eq!(rig.at("build"), [before[1][0] + 40.0, before[1][1]]);
        }
    }

    // Tab from the card of one step to that of the other.
    let mut rig = open();
    rig.tab_to(Role::Button, "accept, approval, ready");
    rig.press_at_once(&[tab, delete]);
    assert_eq!(rig.steps(), ["accept"]);
}

/// `mid` with a step on each side of it. They run in the order of their names.
fn cross() -> Value {
    let step = json!({ "type": "command", "run": "true" });
    let order = ["down", "left", "mid", "right", "up"];
    let links = order
        .windows(2)
        .map(|pair| json!({ "from": pair[0], "on": "done", "to": pair[1] }));
    json!({
        "version": 1,
        "name": "flow",
        "steps": { "down": step, "left": step, "mid": step, "right": step, "up": step },
        "links": links.collect::<Vec<_>>(),
        "layout": {
            "down": [240, 240], "left": [0, 120], "mid": [240, 120],
            "right": [480, 120], "up": [240, 0],
        },
    })
}

/// The label of the card of a step of [`cross`].
fn card_of(step: &str) -> String {
    format!("{step}, command, ready")
}

impl Rig {
    /// Checks that the card of `step` has the focus, and that it is selected.
    fn assert_on_card(&self, step: &str, after: &str) {
        let label = card_of(step);
        let card = self.harness.get_by_role_and_label(Role::Button, &label);
        assert!(card.is_focused(), "{step} has the focus after {after}");
        let selected = Selection::Step(step.to_string());
        assert_eq!(self.selected(), &selected, "after {after}");
    }
}

#[test]
fn an_arrow_goes_to_the_next_card_and_selects_it() {
    let sides = [
        (Key::ArrowUp, Key::ArrowDown, "up"),
        (Key::ArrowDown, Key::ArrowUp, "down"),
        (Key::ArrowLeft, Key::ArrowRight, "left"),
        (Key::ArrowRight, Key::ArrowLeft, "right"),
    ];
    for (there, back, side) in sides {
        let mut rig = open_with(&cross());
        rig.tab_to(Role::Button, &card_of("mid"));
        rig.assert_on_card("mid", "Tab");
        rig.press(there);
        rig.assert_on_card(side, "an arrow");
        rig.press(there);
        rig.assert_on_card(side, "an arrow at the edge");
        rig.press(back);
        rig.assert_on_card("mid", "the way back");
        rig.press(there);

        let (mid, before) = (rig.at("mid"), rig.at(side));
        rig.press_with(Modifiers::ALT, Key::ArrowDown);
        assert_eq!(rig.at("mid"), mid);
        assert_eq!(rig.at(side), [before[0], before[1] + 20.0]);
        rig.assert_on_card(side, "Alt+Down");
        rig.press(Key::Delete);
        assert!(!rig.steps().contains(&side), "{side} is deleted");
        assert_eq!(rig.steps().len(), 4);
        assert_eq!(rig.app().session.input, "");
    }
}

#[test]
fn a_card_taken_with_the_mouse_gets_the_focus_of_another_card() {
    for by in [vec2(30.0, 40.0), vec2(0.0, 0.0)] {
        let mut rig = open_with(&cross());
        rig.tab_to(Role::Button, &card_of("mid"));
        let from = rig.card(&card_of("right")).center();
        rig.drag(from, from + by);
        // Longer than a click.
        rig.harness.run_steps(90);
        rig.harness.drop_at(from + by);
        rig.harness.run_steps(3);
        rig.assert_on_card("right", "the mouse");
        rig.press(Key::Delete);
        assert_eq!(rig.steps(), ["down", "left", "mid", "up"]);
    }

    // The list keeps the focus, as it shows the selected step itself.
    let mut rig = open_with(&cross());
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    let from = rig.card(&card_of("right")).center();
    rig.drag(from, from + vec2(30.0, 40.0));
    rig.harness.drop_at(from + vec2(30.0, 40.0));
    rig.harness.run_steps(3);
    assert_eq!(rig.selected(), &Selection::Step("right".to_string()));
    assert!(rig.list_has_focus());
}

#[test]
fn keys_right_after_the_focus_moved_act_on_the_new_card() {
    const NONE: Modifiers = Modifiers::NONE;
    let shift_tab = (Modifiers::SHIFT, Key::Tab);
    let (tab, delete) = ((NONE, Key::Tab), (NONE, Key::Delete));
    let (left, right) = ((NONE, Key::ArrowLeft), (NONE, Key::ArrowRight));
    let nudge = (Modifiers::ALT, Key::ArrowDown);
    // The cards are drawn in the order of their names. What is pressed in one
    // frame each on `mid`, what is gone then, and what has moved.
    let cases = [
        (vec![vec![shift_tab, delete]], Some("left"), None),
        (vec![vec![shift_tab], vec![delete]], Some("left"), None),
        (vec![vec![tab, delete]], Some("right"), None),
        (vec![vec![tab], vec![delete]], Some("right"), None),
        (vec![vec![right, delete]], Some("right"), None),
        (vec![vec![right], vec![delete]], Some("right"), None),
        (vec![vec![left, right, right, delete]], Some("right"), None),
        (vec![vec![shift_tab, nudge]], None, Some("left")),
        (vec![vec![right], vec![nudge]], None, Some("right")),
        (
            vec![vec![nudge, right, nudge, delete]],
            Some("right"),
            Some("mid"),
        ),
        // Right of `left` is `mid`.
        (vec![vec![shift_tab, right, delete]], Some("mid"), None),
        (vec![vec![tab], vec![left], vec![delete]], Some("mid"), None),
        (vec![vec![right, tab, delete]], Some("up"), None),
        (vec![vec![left, shift_tab, delete]], Some("down"), None),
    ];
    for (frames, gone, moved) in cases {
        let mut rig = open_with(&cross());
        rig.tab_to(Role::Button, &card_of("mid"));
        let steps = ["down", "left", "mid", "right", "up"];
        let before = steps.map(|step| rig.at(step));
        for keys in &frames {
            rig.push(keys);
            rig.harness.step();
        }
        rig.harness.run_steps(6);
        let left: Vec<&str> = steps.into_iter().filter(|s| Some(*s) != gone).collect();
        assert_eq!(rig.steps(), left, "{frames:?}");
        for (step, before) in steps.into_iter().zip(before) {
            if Some(step) != gone {
                let by = if moved == Some(step) { 20.0 } else { 0.0 };
                assert_eq!(rig.at(step), [before[0], before[1] + by], "{frames:?}");
            }
        }
    }
}

#[test]
fn keys_that_wait_do_not_follow_the_keyboard_out_of_the_pane() {
    let mut rig = open_beside();
    rig.app_mut().session.input = "draft".to_string();
    rig.app_mut().session.input_cursor = 5;
    rig.select_build();
    let at = rig.node_rect(Role::Log, "Messages").center();
    rig.harness.hover_at(at);
    rig.harness.run_steps(2);
    const NONE: Modifiers = Modifiers::NONE;
    let backspace = (NONE, Key::Backspace);
    rig.push(&[(NONE, Key::ArrowDown), backspace]);
    rig.push_click(at);
    rig.harness.run_steps(6);
    assert_eq!(rig.app().session.input, "draft");
    assert_eq!(rig.steps(), ["accept", "build"]);

    // What is pressed after the click is for the prompt.
    for before_the_click in [&[][..], &[(NONE, Key::ArrowDown), backspace]] {
        rig.app_mut().session.input = "draft".to_string();
        rig.app_mut().session.input_cursor = 5;
        rig.select_build();
        rig.harness.hover_at(at);
        rig.harness.run_steps(2);
        rig.push(before_the_click);
        rig.push_click(at);
        rig.push(&[backspace]);
        rig.harness.input_mut().events.push(Event::Text("p".into()));
        rig.harness.run_steps(6);
        assert_eq!(rig.app().session.input, "drafp", "{before_the_click:?}");
        assert_eq!(rig.steps(), ["accept", "build"]);
    }
}

// ----------------------------------------------------------------- the opening

impl Rig {
    /// Types `command` in the prompt and presses Enter, which runs it.
    pub(crate) fn run_command(&mut self, command: &str) {
        self.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        self.harness.run_steps(2);
        self.type_text(command);
        // A completion takes the first Enter.
        for _ in 0..2 {
            if !self.app().session.input.is_empty() {
                self.push(&[(Modifiers::NONE, Key::Enter)]);
                self.harness.step();
            }
        }
        assert_eq!(self.app().session.input, "", "{command} was run");
    }

    /// Whether the field for the name of a new workflow has the focus.
    fn name_has_focus(&self) -> bool {
        self.harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL)
            .is_focused()
    }
}

#[test]
fn opening_the_editor_gives_it_the_keyboard() {
    let mut rig = rig();
    rig.run_command("/workflow edit flow");
    rig.settle();
    assert_eq!(rig.steps(), ["accept", "build"]);
    rig.assert_editor_has_the_keyboard("/workflow edit");
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));

    // From the prompt, with the pane open already.
    rig.run_command("/workflow new demo");
    rig.settle();
    assert_eq!(rig.steps(), [""; 0]);
    rig.assert_editor_has_the_keyboard("/workflow new");

    rig.act(App::close_workflow_editor);
    rig.act(|app| app.answer_workflow_question(Answer::Discard));
    rig.harness.run_steps(20);
    assert!(rig.app().workflow_editor.document.is_none());
    rig.run_in_palette("Edit Workflow", |id| id.ends_with("workflow.edit"));
    rig.settle();
    assert!(rig.name_has_focus(), "the start screen");
    rig.type_text("other");
    assert_eq!(rig.app().session.input, "");

    // A file that cannot be opened leads to the start screen.
    rig.press(Key::Escape);
    rig.run_command("/workflow edit missing");
    rig.settle();
    assert!(rig.app().workflow_editor.error.is_some());
    assert!(rig.name_has_focus(), "the start screen with an error");
}

#[test]
fn the_palette_opens_the_editor_over_a_draft() {
    let mut rig = open();
    rig.press(Key::Escape);
    rig.type_text("a draft");
    rig.run_in_palette("Edit Workflow", |id| id.ends_with("workflow.edit"));
    rig.settle();
    rig.assert_editor_has_the_keyboard("Edit Workflow");
    assert_eq!(rig.app().session.input, "a draft");
}

#[test]
fn opening_does_not_take_the_keyboard_from_someone_who_went_on() {
    for goes_on in [
        "same frame",
        "types",
        "erases",
        "Left",
        "Right",
        "Home",
        "End",
        "clicks",
        "focuses",
        "sidebar",
    ] {
        let mut rig = rig_beside(one_file_at_a_time());
        rig.show_sessions();
        rig.harness
            .get_by_role_and_label(Role::Button, "Collapse all expanded blocks")
            .focus();
        rig.harness.run_steps(2);
        let button = rig.harness.ctx.memory(|m| m.focused()).expect("a focus");
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        rig.runtime.spawn_blocking(move || wait.recv());
        if goes_on == "same frame" {
            rig.act(|app| app.edit_workflow("flow".to_string()));
            rig.harness.input_mut().events.push(Event::Text("x".into()));
            rig.harness.step();
        } else {
            rig.run_command("/workflow edit flow");
        }
        match goes_on {
            "types" => rig.harness.input_mut().events.push(Event::Text("x".into())),
            "erases" => {
                rig.harness.input_mut().events.push(Event::Text("x".into()));
                rig.push(&[(Modifiers::NONE, Key::Backspace)]);
            }
            "Left" => rig.push(&[(Modifiers::NONE, Key::ArrowLeft)]),
            "Right" => rig.push(&[(Modifiers::NONE, Key::ArrowRight)]),
            "Home" => rig.push(&[(Modifiers::NONE, Key::Home)]),
            "End" => rig.push(&[(Modifiers::NONE, Key::End)]),
            "clicks" => {
                let at = rig.node_rect(Role::Log, "Messages").center();
                rig.push_click(at);
            }
            "focuses" => rig.harness.ctx.memory_mut(|m| m.request_focus(button)),
            "sidebar" => rig.push(&[(Modifiers::ALT, Key::S)]),
            _ => {}
        }
        rig.harness.run_steps(3);
        assert!(rig.app().workflow_editor_busy(), "the file is not read yet");
        go_on.send(()).expect("the file is held up");
        rig.settle();
        assert_eq!(rig.steps(), ["accept", "build"]);
        assert!(!rig.list_has_focus(), "{goes_on}");
        if goes_on == "sidebar" {
            assert!(rig.app().sidebar.focused);
            rig.press(Key::Escape);
        }
        rig.assert_typing_reaches_the_prompt(goes_on);
    }
}

#[test]
fn an_opened_editor_gets_the_keyboard_after_a_dialog_and_from_the_sidebar() {
    let mut rig = rig();
    rig.run_command("/workflow edit flow");
    // The palette opens before the pane has the keyboard.
    rig.push(&[(CTRL, Key::P)]);
    rig.harness.step();
    assert!(rig.app().palette.is_some());
    rig.type_text("mod");
    rig.settle();
    rig.press(Key::Escape);
    rig.assert_editor_has_the_keyboard("the palette");

    rig.show_sessions();
    rig.press_with(Modifiers::ALT, Key::S);
    assert!(rig.app().sidebar.focused);
    rig.run_in_palette("Edit Workflow", |id| id.ends_with("workflow.edit"));
    rig.settle();
    assert!(!rig.app().sidebar.focused);
    rig.assert_editor_has_the_keyboard("the sidebar");
}

#[test]
fn a_question_takes_the_keyboard_only_from_someone_who_asked() {
    let mut rig = open_in(rig_beside(one_file_at_a_time()), &flow());
    rig.click(ADD_AGENT);
    rig.run_command("/quit");
    rig.harness.run_steps(3);
    assert!(rig.app().workflow_editor.question.is_some());
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "", "the question has it");
    rig.act(|app| app.answer_workflow_question(Answer::Cancel));
    rig.harness.run_steps(3);
    rig.assert_editor_has_the_keyboard("the question");

    // What is typed right behind the command is for the prompt.
    rig.press(Key::Escape);
    rig.type_text("/quit");
    for _ in 0..2 {
        if rig.app().session.input == "/quit" {
            rig.push(&[(Modifiers::NONE, Key::Enter)]);
            rig.harness.input_mut().events.push(Event::Text("x".into()));
            rig.harness.step();
        }
    }
    rig.harness.run_steps(3);
    assert!(rig.app().workflow_editor.question.is_some());
    assert_eq!(rig.app().session.input, "x");
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "x", "the question has it");
    rig.act(|app| app.answer_workflow_question(Answer::Cancel));
    rig.harness.run_steps(3);
    rig.assert_typing_reaches_the_prompt("typing behind the command");
    rig.click(ADD_AGENT);

    // The save finds another text in the file after the person has gone on.
    rig.write("flow", "{}");
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    rig.runtime.spawn_blocking(move || wait.recv());
    rig.push(&[(CTRL, Key::S)]);
    rig.harness.step();
    let at = rig.node_rect(Role::Log, "Messages").center();
    rig.press_at(at);
    assert!(rig.app().workflow_editor.question.is_none());
    drop(go_on);
    rig.settle();
    assert!(rig.app().workflow_editor.question.is_some());
    let before = rig.app().session.input.clone();
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, before, "the question has it");
    rig.act(|app| app.answer_workflow_question(Answer::Cancel));
    rig.harness.run_steps(3);
    rig.assert_typing_reaches_the_prompt("a save that failed later");
}

#[test]
fn escape_ends_a_drag_and_not_the_turn() {
    let mut rig = open();
    let stopped = Arc::new(AtomicBool::new(false));
    let app = rig.app_mut();
    app.session.is_processing = true;
    app.session.cancel_flag = Some(Arc::clone(&stopped));
    let text = rig.document().text().to_string();
    let before = rig.card("accept, approval, ready");
    let to = before.center() + vec2(30.0, 60.0);
    rig.drag(before.center(), to);
    // The person goes on in the prompt while they hold the card.
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    assert_ne!(rig.card("accept, approval, ready"), before);
    rig.press(Key::Escape);
    assert_eq!(rig.card("accept, approval, ready"), before);
    assert!(!stopped.load(Ordering::Relaxed), "the turn goes on");
    rig.harness.drop_at(to);
    rig.harness.run_steps(3);
    assert_eq!(rig.document().text(), text);
    rig.press(Key::Escape);
    rig.press(Key::Escape);
    assert!(stopped.load(Ordering::Relaxed), "a fresh press stops it");
}

// ------------------------------------------------------------------- the sizes

#[test]
fn narrow_pane_keeps_every_control_reachable() {
    let app = open_document();
    let palette = palette("document-light");
    let size = vec2(280.0, 500.0);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::Off);
        })
        .build_ui_state(
            move |ui, app: &mut App| workflow_editor_ui(ui, app, &palette),
            app,
        );
    harness.run_steps(3);
    let pane = Rect::from_min_size(Pos2::ZERO, size);
    let mut left: Vec<&str> = vec![
        ADD_AGENT,
        ADD_COMMAND,
        ADD_CHECK,
        ADD_APPROVAL,
        ARRANGE,
        FIT,
        SAVE,
        STEPS_LABEL,
        "build, command, ready",
        "accept, approval, ready",
    ];
    for _ in 0..60 {
        harness.key_press(Key::Tab);
        harness.run_steps(12);
        let reached = left.iter().position(|label| {
            let mut nodes = harness.query_all_by_label(label);
            nodes.any(|node| node.is_focused() && pane.contains_rect(node.rect()))
        });
        if let Some(reached) = reached {
            left.remove(reached);
        }
    }
    assert_eq!(left, [""; 0], "Tab brings each of them into view");
    for label in [ADD_APPROVAL, RUN, UNDO, REDO, SAVE] {
        let rect = harness.get_by_role_and_label(Role::Button, label).rect();
        assert!(
            rect.left() >= pane.left() && rect.right() <= pane.right(),
            "{label}: {rect}"
        );
    }
}

#[test]
fn errors_stay_in_sight_in_a_narrow_pane() {
    let app = open_document();
    let palette = palette("document-light");
    let size = vec2(280.0, 500.0);
    let mut harness = Harness::builder().with_size(size).build_ui_state(
        move |ui, app: &mut App| workflow_editor_ui(ui, app, &palette),
        app,
    );
    harness.run_steps(3);
    // Down to the graph.
    let card = "accept, approval, ready";
    for _ in 0..60 {
        let is_reached = harness
            .query_all_by_role_and_label(Role::Button, card)
            .any(|card| card.is_focused());
        if is_reached {
            break;
        }
        harness.key_press(Key::Tab);
        harness.run_steps(6);
    }
    let pane = Rect::from_min_size(Pos2::ZERO, size);
    let long = "It cannot be read. ".repeat(40);
    harness.state_mut().workflow_editor.error = Some(long.clone());
    harness.state_mut().workflow_editor.refused = Some("There is such a link.".to_string());
    harness.state_mut().quit_confirm_open = true;
    harness.run_steps(6);
    let shown: String = format!("{}...", long.chars().take(600).collect::<String>());
    let error = harness.get_by_role_and_label(Role::Alert, &shown).rect();
    assert!(pane.contains(error.left_top()), "{error}");

    harness.state_mut().workflow_editor.error = None;
    harness.state_mut().quit_confirm_open = false;
    harness.run_steps(6);
    let refused = harness.get_by_role_and_label(Role::Alert, "There is such a link.");
    assert!(pane.contains_rect(refused.rect()), "{}", refused.rect());
}

/// An App with [`flow`] open, without a window or files.
fn open_document() -> App {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut app = support::make_app();
    let file = codemason_agent::workflow::WorkflowFile {
        name: "flow".to_string(),
        path: PathBuf::from("/project/.codemason/workflows/flow.json"),
        scope: codemason_agent::workflow::Scope::Project,
    };
    let document = Document::open(file, flow().to_string(), vec!["general".to_string()]);
    app.workflow_editor.document = Some(document.expect("a valid file"));
    app
}

fn palette(theme: &str) -> codemason_gui::palette::Palette {
    codemason_gui::palette::Palette::from_tokens(
        &codemason_app_core::theme_tokens::ThemeCatalog::builtin()
            .get(theme)
            .expect("built-in"),
    )
}

#[test]
fn long_and_odd_text_is_literal_and_whole_on_hover() {
    let mut rig = rig();
    let long = format!(
        "**bold** [link](http://example.com) {}",
        "long ".repeat(200)
    );
    rig.app_mut().workflow_editor.raise = true;
    rig.app_mut().workflow_editor.error = Some(long.clone());
    rig.harness.run_steps(20);
    let shown: String = format!("{}...", long.chars().take(600).collect::<String>());
    let banner = rig
        .harness
        .get_by_role_and_label(Role::Alert, &shown)
        .rect();
    assert!(!rig.is_shown(&long));
    rig.harness.hover_at(banner.center());
    rig.harness.run_steps(40);
    assert!(rig.is_shown(&long));
    assert!(!dialogs::locks_prompt(rig.app()));
}

#[test]
fn an_image_pasted_in_the_pane_is_not_attached_to_the_chat() {
    let image = || {
        let pixels = vec![egui::Color32::RED; 4];
        Event::PasteImage(Arc::new(egui::ColorImage::new([2, 2], pixels)))
    };
    let mut rig = open();
    rig.click(ADD_AGENT);
    rig.harness.event(image());
    rig.harness.run_steps(3);
    assert_eq!(
        rig.app().session.pending_attachments,
        [""; 0].map(PathBuf::from)
    );
    rig.press(Key::Escape);
    rig.harness.event(image());
    rig.harness.run_steps(3);
    assert_eq!(rig.app().session.pending_attachments.len(), 1);
}

#[test]
fn opening_again_brings_a_covered_pane_to_the_front() {
    let mut app = open_document();
    app.sidebar.visible = false;
    let shell = Shell::new(app);
    let mut harness = Harness::builder()
        .with_size(WINDOW)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(3);
    let state = |harness: &Harness<'_, Shell>| {
        let layout = harness.state().layout();
        layout.panel_state(&PaneId::Workflow)
    };
    assert_eq!(state(&harness), PanelState::Open, "covered");
    harness.state_mut().app_mut().workflow_editor.raise = true;
    harness.run_steps(2);
    assert_eq!(state(&harness), PanelState::Front);
    assert!(
        !harness.state().app().workflow_editor.raise,
        "it is done once"
    );
}

/// The list gets the focus by a press on a row, and not by one on itself.
#[test]
fn a_press_on_a_row_brings_the_whole_list_into_view() {
    let mut rig = open();
    rig.harness.set_size(egui::vec2(500.0, 700.0));
    rig.harness.run_steps(20);
    let header = rig.node_rect(Role::Button, "Close").bottom();
    let list = rig.node_rect(Role::ListBox, STEPS_LABEL);
    rig.harness
        .get_by_role_and_label(Role::Button, "Arrange")
        .focus();
    rig.harness.run_steps(3);
    assert!(!rig.list_has_focus());
    // Its last row is all that is left in sight.
    rig.wheel_down_at(list.center(), list.bottom() - header - 40.0);
    let moved = rig.node_rect(Role::ListBox, STEPS_LABEL);
    assert!(moved.top() < header, "{moved} {header}");
    rig.press_at(moved.center_bottom() - egui::vec2(0.0, 14.0));
    rig.harness.run_steps(20);
    assert!(rig.list_has_focus());
    let shown = rig.node_rect(Role::ListBox, STEPS_LABEL);
    assert!(shown.top() >= header, "{shown} {header}");
}

/// A Team step is added from the buttons by keyboard, and the file becomes version 2.
#[test]
fn a_team_is_added_from_the_menu_by_keyboard() {
    let mut rig = open();
    rig.tab_to(Role::Button, ADD_TEAM);
    rig.press(Key::Enter);
    let file: Value = serde_json::from_str(rig.document().text()).expect("json");
    assert_eq!(file["version"], 2);
    assert!(
        file["steps"].to_string().contains("\"type\":\"team\""),
        "{file}"
    );
}

/// The fields of a Team step are typed into and saved in the file.
#[test]
fn the_team_settings_edit_blueprint_context_and_time_limit() {
    let mut rig = open();
    rig.click(ADD_TEAM);
    rig.tab_to(Role::TextInput, BLUEPRINT);
    rig.type_text("pair");
    rig.tab_to(Role::MultilineTextInput, CONTEXT);
    rig.type_text("Look at the parser.");
    rig.tab_to(Role::TextInput, TEAM_MODEL);
    rig.type_text("provider/model");
    rig.tab_to(Role::TextInput, TIMEOUT);
    rig.type_text("120");
    let file: Value = serde_json::from_str(rig.document().text()).expect("json");
    let team = file["steps"]
        .as_object()
        .expect("steps")
        .values()
        .find(|step| step["type"] == "team")
        .expect("a team step");
    assert_eq!(team["blueprint"], "pair");
    assert_eq!(team["context"], "Look at the parser.");
    assert_eq!(team["model"], "provider/model");
    assert_eq!(team["timeout_secs"], 120);
}

/// Each key is saved, so a space must stay until the next word is typed.
#[test]
fn the_name_of_a_shared_window_can_have_two_words() {
    let mut rig = open();
    rig.click(ADD_DESKTOP);
    rig.tab_to(Role::TextInput, SHARED_WINDOW);
    for part in ["Editor", " ", "2"] {
        rig.type_text(part);
    }
    let file: Value = serde_json::from_str(rig.document().text()).expect("json");
    let steps = file["steps"].as_object().expect("steps");
    let desktop = steps.values().find(|step| step["type"] == "desktop");
    assert_eq!(desktop.expect("a desktop step")["app"], "Editor 2");
}

/// The box says "Add", so its buttons do not; a screen reader still hears it.
#[test]
fn the_buttons_that_add_a_step_stand_in_a_box_that_says_add() {
    let rig = open();
    let shapes = &rig.harness.output().shapes;
    let is_drawn = |wanted: &str| {
        shapes.iter().any(|it| match &it.shape {
            egui::Shape::Text(text) => text.galley.text() == wanted,
            _ => false,
        })
    };
    assert!(is_drawn(ADD_BOX));
    for (text, name) in [("Agent", ADD_AGENT), ("Desktop", ADD_DESKTOP)] {
        assert!(is_drawn(text), "{text}");
        assert!(!is_drawn(name), "{name}");
        rig.node_rect(Role::Button, name);
    }
}

/// A desktop step is added by keyboard, its fields are saved in the file, which becomes
/// version 3, and its time limit cannot be left out.
#[test]
fn a_desktop_step_is_added_and_edited_by_keyboard() {
    let mut rig = open();
    rig.tab_to(Role::Button, ADD_DESKTOP);
    rig.press(Key::Enter);
    rig.tab_to(Role::TextInput, SHARED_WINDOW);
    rig.type_text("Editor");
    rig.tab_to(Role::MultilineTextInput, GOAL);
    rig.type_text("The file is saved.");
    let desktop = |rig: &Rig| {
        let file: Value = serde_json::from_str(rig.document().text()).expect("json");
        assert_eq!(file["version"], 3);
        let steps = file["steps"].as_object().expect("steps").clone();
        let mut steps = steps.into_iter().map(|(_, step)| step);
        steps.find(|step| step["type"] == "desktop").expect("it")
    };
    let step = desktop(&rig);
    assert_eq!(step["app"], "Editor");
    assert_eq!(step["goal"], "The file is saved.");
    assert_eq!(step["timeout_secs"], 300);

    rig.tab_to(Role::TextInput, TIMEOUT);
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    rig.press(Key::Backspace);
    assert_eq!(desktop(&rig)["timeout_secs"], 300, "not taken out");
    rig.type_text("90");
    assert_eq!(desktop(&rig)["timeout_secs"], 90);
}

/// The picture of a Team step in the editor, for the manual. Made with the
/// `screenshots` feature; see `screenshots.rs`.
#[cfg(feature = "screenshots")]
#[test]
fn test_picture_team_step() {
    let mut rig = open();
    rig.click(ADD_TEAM);
    rig.tab_to(Role::TextInput, BLUEPRINT);
    rig.type_text("pair");
    rig.tab_to(Role::MultilineTextInput, CONTEXT);
    rig.type_text("Look at the parser.");
    rig.harness.event(Event::PointerGone);
    rig.harness.run_steps(20);
    let image = rig.harness.render().expect("the window is rendered");
    let folder = crate::test_temp_root().join("screenshots/workflows");
    std::fs::create_dir_all(&folder).expect("folder");
    image
        .save(folder.join("team-step.png"))
        .expect("the picture is written");
}

/// The picture of a desktop step in the editor, for the manual, as
/// [`test_picture_team_step`].
#[cfg(feature = "screenshots")]
#[test]
fn test_picture_desktop_step() {
    let desk = codemason_config::desk::DeskConfig {
        on: true,
        proof: "proof".into(),
    };
    codemason_config::desk::start(&desk, true);
    let mut rig = open();
    rig.click(ADD_DESKTOP);
    rig.tab_to(Role::TextInput, SHARED_WINDOW);
    rig.type_text("Editor");
    rig.tab_to(Role::MultilineTextInput, GOAL);
    rig.type_text("The file is saved.");
    rig.harness.event(Event::PointerGone);
    rig.harness.run_steps(20);
    let image = rig.harness.render().expect("the window is rendered");
    let folder = crate::test_temp_root().join("screenshots/workflows");
    std::fs::create_dir_all(&folder).expect("folder");
    image
        .save(folder.join("desktop-step.png"))
        .expect("the picture is written");
}

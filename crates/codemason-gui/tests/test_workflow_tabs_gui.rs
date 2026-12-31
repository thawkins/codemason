//! The Transcript and Workflow tabs in the window: which one is in front, who
//! has the keyboard, and what each side of the Workflow tab keeps and reads.
//!
//! Every test drives the whole window with presses and clicks, over a project
//! folder of its own. A stored run is owned by another process that is alive.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_agent::message::Message;
use codemason_app_core::app::{
    App, ConfiguredProvider, MessageOrigin, PendingQuestion, PlanApprovalState, ProviderSource,
    QuestionRequest, QueuedInput,
};
use codemason_app_core::research_progress::{ResearchProgress, SessionPhase, StepStatus};
use codemason_app_core::status_text;
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::Shell;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::keys::load_keymap;
use codemason_gui::panels::plan_widget::PLAN_WAITING_LABEL;
use codemason_gui::panels::workflow::{
    CANCEL_RUN, NOTE_LABEL, RUN_LABEL, STEPS_LABEL as RUN_STEPS_LABEL,
};
use codemason_gui::panels::workflow_editor::{
    ADD_AGENT, NAME_LABEL, STEPS_LABEL as EDIT_STEPS_LABEL,
};
use codemason_gui::panels::workflow_tab::{CLOSE, EDIT, NO_ACTIVE_WORKFLOW, RUN};
use codemason_gui::shell::PROMPT_LABEL;
use codemason_storage::{NewWorkflowRun, WorkflowRunStatus, WorkflowStepStatus};
use craft_keymap::Platform;
use craft_ui::docking::{Action, Layout, PanelState, Placement, Zone};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

const WINDOW: Vec2 = vec2(1400.0, 900.0);

/// The least window in which every pane has a place.
const NARROW: Vec2 = vec2(760.0, 700.0);

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// The file with the keys that a person has changed.
const KEYS: &str = "gui-keys.json";

/// The process that owns the stored runs.
const OWNER: &str = "other";

/// A running window over a project folder of its own.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    dir: tempfile::TempDir,
    _config: support::ScratchGlobalConfig,
}

/// What a person does at the keyboard.
enum Input {
    Press(Modifiers, Key),
    Text(&'static str),
}

/// The workflow `flow`: `build`, which leads to the approval `accept`.
fn flow() -> String {
    json!({
        "version": 1,
        "name": "flow",
        "steps": {
            "accept": { "type": "approval", "message": "Fine?" },
            "build": { "type": "command", "run": "true" },
        },
        "links": [{ "from": "build", "on": "done", "to": "accept" }],
    })
    .to_string()
}

fn rig() -> Rig {
    rig_with(WINDOW, Platform::Linux, Some(&default_layout()))
}

/// The default layout after `action`.
fn layout_after(action: Action<PaneId>) -> Layout<PaneId> {
    let mut layout = default_layout();
    layout.apply(action).expect("a valid action");
    layout
}

/// A window of this size over a project with the workflow [`flow`].
fn rig_with(size: Vec2, platform: Platform, layout: Option<&Layout<PaneId>>) -> Rig {
    let dir = crate::scratch_tempdir("workflow-tabs-");
    if let Some(layout) = layout {
        save_dock(&layout_file(dir.path()), layout, &HiddenPanes::new()).expect("save layout");
    }
    rig_over(dir, size, platform)
}

/// The default layout with the workflow to the right of the transcript.
fn beside() -> Layout<PaneId> {
    layout_after(Action::Move {
        panel: PaneId::Workflow,
        anchor: PaneId::Messages,
        placement: Placement::Split(Zone::Right),
    })
}

/// Runs git in `dir`, without the settings of the person who runs the tests.
fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// The file with the layout of the window over the project in `dir`.
fn layout_file(dir: &Path) -> PathBuf {
    dir.join("gui-layout.json")
}

fn rig_over(dir: tempfile::TempDir, size: Vec2, platform: Platform) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    // A project in it can have sessions on branches.
    let config = json!({ "dirs": { "allowed_roots": [dir.path()] } });
    let config = support::scratch_global_config(&config.to_string());
    let workflows = dir.path().join(".codemason/workflows");
    std::fs::create_dir_all(&workflows).expect("folder");
    std::fs::write(workflows.join("flow.json"), flow()).expect("write");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.sidebar.visible = false;
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let (keymap, warnings) = load_keymap(platform, &dir.path().join(KEYS));
    assert_eq!(warnings, Vec::<String>::new());
    let shell = Shell::new(app)
        .with_layout_file(layout_file(dir.path()))
        .with_keymap(keymap)
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(5);
    Rig {
        runtime,
        harness,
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

    /// Draws frames until `done`.
    fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self.app()) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.run_steps(20);
    }

    /// Draws frames until both sides have read what they show.
    fn settle(&mut self) {
        self.harness.run_steps(2);
        self.step_until("everything is read", |app| {
            !app.workflow_editor_busy() && !app.workflow_pane.is_reading()
        });
        // The line that says why `Run` is not available is above the other buttons,
        // so a press misses them if it goes away meanwhile.
        let deadline = Instant::now() + Duration::from_secs(30);
        let looks_up = |rig: &Self| {
            let mut lines = rig.harness.query_all_by_label_contains("Looking up");
            lines.next().is_some()
        };
        while looks_up(self) {
            assert!(Instant::now() < deadline, "never: the file is looked up");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.run_steps(2);
    }

    fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    /// Goes to the transcript by keyboard.
    fn alt_1(&mut self) {
        self.press_with(Modifiers::ALT, Key::Num1);
    }

    /// Goes to the workflow by keyboard.
    fn alt_2(&mut self) {
        self.press_with(Modifiers::ALT, Key::Num2);
    }

    /// Draws one frame that has all of these presses, as a slow one does.
    fn in_one_frame(&mut self, input: &[Input]) {
        let events = &mut self.harness.input_mut().events;
        for input in input {
            match input {
                Input::Text(text) => events.push(Event::Text((*text).to_string())),
                Input::Press(modifiers, key) => {
                    for pressed in [true, false] {
                        events.push(Event::Key {
                            key: *key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: *modifiers,
                        });
                    }
                }
            }
        }
        self.harness.run_steps(8);
    }

    /// What the name field of the start screen holds.
    fn new_name(&self) -> String {
        let field = self
            .harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL);
        field.accesskit_node().value().unwrap_or_default()
    }

    /// Stores and opens a session with this title.
    fn open_session(&mut self, title: &str) -> String {
        self.act(|app| app.open_new_session().expect("a session"));
        let id = self.app().session.session_id.clone().expect("its id");
        let storage = &self.app().storage;
        storage.update_session(&id, title).expect("name it");
        self.app_mut().sidebar.dirty = true;
        self.harness.run_steps(5);
        id
    }

    /// Asks for a session on a new branch, which is made in the background, and
    /// waits until it is there. The next frame hears about it.
    fn make_branch_session(&mut self, branch: &str) {
        let repo = self.dir.path().join("repo");
        if !repo.exists() {
            std::fs::create_dir(&repo).expect("folder");
            git(&repo, &["init", "--quiet", "--initial-branch=main"]);
            let commit = ["commit", "--quiet", "--allow-empty", "-m", "initial"];
            git(&repo, &commit);
        }
        let trees = self.dir.path().join("trees");
        self.act(|app| {
            app.worktree_root = Some(trees);
            let project = app.project_manager_for_test().resolve_for_dir(&repo);
            let project = project.expect("project");
            app.open_new_session_in_project(&project, Some(branch), Some(branch))
                .expect("it is being made");
        });
    }

    /// Draws frames until the session on `branch` is the one that is open.
    fn wait_for_branch_session(&mut self, branch: &str) {
        let before = self.app().session.session_id.clone();
        self.make_branch_session(branch);
        self.step_until("the session is there", |app| {
            app.session.session_id != before
        });
    }

    /// The row of a session in the sidebar. The window's title has its name too.
    fn session_row(&self, title: &str) -> Rect {
        let nodes = self.harness.query_all_by_label_contains(title);
        let mut rows = nodes.map(|node| node.rect());
        rows.find(|rect| rect.right() < 400.0 && rect.top() > 100.0)
            .expect("the row of the session")
    }

    /// Brings the sidebar with the sessions to the front of its tabs.
    fn show_sessions(&mut self) {
        let tabs = self.harness.query_all_by_role(Role::Tab);
        let is_it = |label: &str| label.starts_with("Sessions");
        let tab = tabs
            .into_iter()
            .find(|tab| tab.accesskit_node().label().is_some_and(|it| is_it(&it)))
            .expect("the tab of the sessions")
            .rect();
        self.click_at(tab.center());
    }

    fn type_text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    fn click_at(&mut self, at: Pos2) {
        self.harness.hover_at(at);
        self.harness.drag_at(at);
        self.harness.drop_at(at);
        self.harness.run_steps(3);
    }

    fn rect(&self, role: Role, label: &str) -> Rect {
        self.harness.get_by_role_and_label(role, label).rect()
    }

    fn click(&mut self, role: Role, label: &str) {
        let at = self.rect(role, label).center();
        self.click_at(at);
    }

    fn is_shown(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn has_focus(&self, role: Role, label: &str) -> bool {
        let mut nodes = self.harness.query_all_by_role_and_label(role, label);
        nodes.any(|node| node.is_focused())
    }

    /// Presses Tab until the control with this role and label has the focus.
    fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..80 {
            if self.has_focus(role, label) {
                return;
            }
            self.press(Key::Tab);
        }
        panic!("Tab never reached {label}");
    }

    fn state_of(&self, pane: PaneId) -> PanelState {
        self.harness.state().layout().panel_state(&pane)
    }

    /// Which of the two tabs is in front, when they share a group.
    fn front(&self) -> PaneId {
        let panes = [PaneId::Messages, PaneId::Workflow];
        let is_front = |pane: &PaneId| self.state_of(*pane) == PanelState::Front;
        let front: Vec<PaneId> = panes.into_iter().filter(is_front).collect();
        let [front] = front[..] else {
            panic!("one is in front, not {front:?}");
        };
        front
    }

    /// Checks that the prompt takes what is typed.
    fn assert_prompt_has_the_keyboard(&mut self, after: &str) {
        let before = self.app().session.input.clone();
        self.type_text("p");
        assert_eq!(
            self.app().session.input,
            format!("{before}p"),
            "after {after}"
        );
    }

    /// Checks that this control has the focus and the prompt gets nothing.
    fn assert_has_the_keyboard(&mut self, role: Role, label: &str, after: &str) {
        let before = self.app().session.input.clone();
        assert!(self.has_focus(role, label), "{label}, after {after}");
        self.type_text("w");
        self.press(Key::Space);
        assert_eq!(self.app().session.input, before, "after {after}");
    }

    /// Opens [`flow`] in the editor, without giving it the keyboard.
    fn open_flow(&mut self) {
        self.act(|app| app.edit_workflow("flow".to_string()));
        self.app_mut().workflow_editor.asked_for = false;
        self.settle();
        assert!(self.app().workflow_editor.document.is_some());
    }

    /// Stores the run `id` of [`flow`] as another process would: `build` is done
    /// and `accept` waits.
    fn store_run(&self, id: &str) {
        let storage = &self.app().storage;
        let run = NewWorkflowRun {
            id: id.to_string(),
            name: "flow".to_string(),
            source: flow(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: self.app().cwd_path.display().to_string(),
            run_session_id: format!("session-{id}"),
            starter_session_id: None,
        };
        storage
            .insert_workflow_run(&run, OWNER, i64::MAX / 2)
            .expect("run");
        let waiting = WorkflowStepStatus::Waiting;
        let started = storage.start_workflow_step(id, OWNER, "accept", waiting, false, 1);
        assert_eq!(started.expect("step"), Some(1));
    }

    fn end_run(&self, id: &str) {
        let storage = &self.app().storage;
        let ended = WorkflowRunStatus::Completed;
        assert!(
            storage
                .end_workflow_run(id, OWNER, ended, None, 9)
                .expect("end")
        );
    }

    /// Shows the run `id`, without giving it the keyboard.
    fn open_run(&mut self, id: &str) {
        self.act(|app| app.open_workflow_pane(Some(id.to_string())));
        self.settle();
        assert_eq!(self.shown_run(), Some(id));
    }

    fn shown_run(&self) -> Option<&str> {
        let run = self.app().workflow_pane.run.as_ref()?;
        Some(&run.report.run.id)
    }

    /// Types a command into the prompt and runs it.
    fn run_command(&mut self, command: &str) {
        self.alt_1();
        self.type_text(command);
        // A completion takes the first Enter.
        for _ in 0..2 {
            if !self.app().session.input.is_empty() {
                self.press(Key::Enter);
            }
        }
        assert_eq!(self.app().session.input, "", "{command} was run");
        self.settle();
    }

    /// [`Self::run_command`] with the workflow in front, after a press on the
    /// prompt.
    fn run_covered(&mut self, command: &str) {
        self.alt_2();
        self.click(Role::MultilineTextInput, PROMPT_LABEL);
        self.type_text(command);
        for _ in 0..2 {
            if !self.app().session.input.is_empty() {
                self.press(Key::Enter);
            }
        }
        assert_eq!(self.app().session.input, "", "{command} was run");
        self.harness.run_steps(5);
    }

    /// Puts `count` long messages in the transcript.
    fn add_messages(&mut self, count: usize) {
        let from = self.app().session.messages.len();
        for index in from..from + count {
            let text = format!("Message {index}\n\n{}", "More of it. ".repeat(60));
            let message = Message::assistant_text("session", text);
            self.app_mut().session.messages.push(message);
        }
        self.harness.run_steps(10);
    }

    /// The messages whose first line is in sight.
    fn messages_in_sight(&self) -> Vec<String> {
        let log = self.rect(Role::Log, "Messages");
        self.harness
            .query_all_by_label_contains("Message ")
            .filter(|node| log.contains(node.rect().center()))
            .filter_map(|node| node.accesskit_node().value())
            .collect()
    }
}

/// The groups of controls from which the tabs are switched.
const FROM: [&str; 7] = [
    "the prompt",
    "the step list",
    "a card",
    "the name field",
    "the list of the run",
    "a note",
    "the sidebar",
];

/// A window in which the keyboard is where `from` says, and the control that has
/// it when the person goes back to the workflow.
fn rig_from(from: &str, platform: Platform) -> (Rig, Role, &'static str) {
    let mut rig = rig_with(WINDOW, platform, None);
    let edit_list = (Role::ListBox, EDIT_STEPS_LABEL);
    let run_list = (Role::ListBox, RUN_STEPS_LABEL);
    let home = match from {
        "the prompt" => {
            rig.open_flow();
            rig.click(Role::MultilineTextInput, PROMPT_LABEL);
            edit_list
        }
        "the step list" | "a card" => {
            rig.open_flow();
            rig.click(Role::ListBoxOption, "build, command, ready");
            if from == "a card" {
                rig.tab_to(Role::Button, "build, command, ready");
            }
            edit_list
        }
        "the name field" => {
            rig.act(App::open_workflow_editor);
            rig.settle();
            rig.click(Role::TextInput, NAME_LABEL);
            (Role::TextInput, NAME_LABEL)
        }
        "the list of the run" | "a note" => {
            rig.store_run("run-a");
            rig.open_run("run-a");
            rig.click(Role::ListBoxOption, "accept, approval, waiting");
            if from == "a note" {
                rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
            }
            run_list
        }
        "the sidebar" => {
            rig.open_flow();
            rig.app_mut().sidebar.visible = true;
            rig.harness.run_steps(5);
            rig.press_with(Modifiers::ALT, Key::S);
            assert!(rig.app().sidebar.focused);
            edit_list
        }
        _ => unreachable!("{from}"),
    };
    (rig, home.0, home.1)
}

// ------------------------------------------------------------------- the tabs

#[test]
fn transcript_and_workflow_are_tabs_above_the_prompt() {
    for size in [WINDOW, NARROW] {
        let mut rig = rig_with(size, Platform::Linux, None);
        let transcript = rig.rect(Role::Tab, "Transcript");
        let workflow = rig.rect(Role::Tab, "Workflow");
        let prompt = |rig: &Rig| rig.rect(Role::MultilineTextInput, PROMPT_LABEL);
        assert_eq!(transcript.top(), workflow.top(), "one strip");
        assert!(transcript.right() <= workflow.left() + 1.0);
        assert_eq!(rig.front(), PaneId::Messages, "at start");
        let messages = rig.rect(Role::Log, "Messages");
        let before = prompt(&rig);
        assert!(workflow.bottom() <= messages.top());
        assert!(messages.bottom() <= before.top());

        rig.click(Role::Tab, "Workflow");
        assert_eq!(rig.front(), PaneId::Workflow);
        assert!(!rig.is_shown("Messages"), "one covers the other");
        assert_eq!(prompt(&rig), before, "the prompt stays");
        let switch = rig.rect(Role::RadioButton, RUN);
        assert!(switch.top() >= workflow.bottom() && switch.bottom() < before.top());
        assert!(switch.right() < rig.rect(Role::Button, CLOSE).right());
        assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(switch));
    }
}

#[test]
fn alt_1_and_alt_2_switch_the_tab_and_the_keyboard() {
    for from in FROM {
        for goes_to_transcript_first in [false, true] {
            let (mut rig, role, label) = rig_from(from, Platform::Linux);
            if goes_to_transcript_first {
                rig.alt_1();
                assert_eq!(rig.front(), PaneId::Messages, "from {from}");
                assert!(!rig.app().sidebar.focused, "from {from}");
                rig.assert_prompt_has_the_keyboard(from);
            }
            let had_it =
                !goes_to_transcript_first && !["the prompt", "the sidebar"].contains(&from);
            let focused = rig.harness.ctx.memory(|m| m.focused());
            rig.alt_2();
            assert_eq!(rig.front(), PaneId::Workflow, "from {from}");
            assert!(!rig.app().sidebar.focused, "from {from}");
            if had_it {
                let now = rig.harness.ctx.memory(|m| m.focused());
                assert_eq!(now, focused, "{from} keeps it");
            } else {
                rig.assert_has_the_keyboard(role, label, from);
            }
        }
    }
}

#[test]
fn on_macos_they_are_cmd_1_and_cmd_2() {
    const CMD: Modifiers = Modifiers {
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    };
    let (mut rig, role, label) = rig_from("the prompt", Platform::Mac);
    rig.press_with(CMD, Key::Num1);
    assert_eq!(rig.front(), PaneId::Messages);
    rig.assert_prompt_has_the_keyboard("Cmd+1");
    rig.press_with(CMD, Key::Num2);
    assert_eq!(rig.front(), PaneId::Workflow);
    rig.assert_has_the_keyboard(role, label, "Cmd+2");
}

#[test]
fn the_palette_goes_to_a_tab() {
    let mut rig = rig();
    for (title, front) in [
        ("Go to Workflow", PaneId::Workflow),
        ("Go to Transcript", PaneId::Messages),
    ] {
        rig.press_with(CTRL, Key::P);
        rig.type_text(title);
        rig.press(Key::Enter);
        assert!(rig.app().palette.is_none());
        assert_eq!(rig.front(), front, "{title}");
        // The name field of the start screen, then the prompt.
        rig.settle();
        rig.type_text("x");
        let in_prompt = rig.app().session.input.contains('x');
        assert_eq!(in_prompt, front == PaneId::Messages, "{title}");
    }
}

#[test]
fn choosing_a_tab_by_mouse_moves_the_keyboard() {
    let (mut rig, role, label) = rig_from("the prompt", Platform::Linux);
    // Also when the tab is in front already.
    for _ in 0..2 {
        rig.click(Role::Tab, "Workflow");
        rig.assert_has_the_keyboard(role, label, "a click on Workflow");
    }
    for _ in 0..2 {
        rig.click(Role::Tab, "Transcript");
        assert_eq!(rig.front(), PaneId::Messages);
        rig.assert_prompt_has_the_keyboard("a click on Transcript");
    }
    rig.click(Role::Tab, "Workflow");
    assert_eq!(rig.front(), PaneId::Workflow);
    rig.assert_has_the_keyboard(role, label, "a click on Workflow");
}

#[test]
fn a_press_on_the_prompt_keeps_the_workflow_in_front() {
    for from in ["the step list", "the list of the run"] {
        let (mut rig, role, label) = rig_from(from, Platform::Linux);
        rig.click(Role::MultilineTextInput, PROMPT_LABEL);
        assert_eq!(rig.front(), PaneId::Workflow);
        rig.assert_prompt_has_the_keyboard("a press on the prompt");
        rig.harness.run_steps(30);
        rig.assert_prompt_has_the_keyboard("a while");
        assert_eq!(rig.front(), PaneId::Workflow);
        rig.alt_2();
        rig.assert_has_the_keyboard(role, label, "Alt+2");
    }
}

#[test]
fn the_keys_do_nothing_under_a_dialog() {
    let mut rig = rig();
    rig.store_run("run-a");
    rig.open_run("run-a");
    let opened: [(&str, &dyn Fn(&mut Rig)); 3] = [
        ("the palette", &|rig| rig.press_with(CTRL, Key::P)),
        ("the question about quitting", &|rig| {
            rig.act(App::request_quit)
        }),
        ("the question about a run", &|rig| {
            rig.click(Role::Button, CANCEL_RUN);
        }),
    ];
    for (what, open) in opened {
        open(&mut rig);
        rig.harness.run_steps(3);
        rig.alt_1();
        assert_eq!(rig.front(), PaneId::Workflow, "under {what}");
        rig.press(Key::Escape);
        rig.harness.run_steps(5);
        rig.alt_1();
        assert_eq!(rig.front(), PaneId::Messages, "after {what}");
        // The other way. The question about a run is open only over the run.
        if what != "the question about a run" {
            open(&mut rig);
            rig.harness.run_steps(3);
            rig.alt_2();
            assert_eq!(rig.front(), PaneId::Messages, "under {what}");
            rig.press(Key::Escape);
            rig.harness.run_steps(5);
        }
        rig.alt_2();
        assert_eq!(rig.front(), PaneId::Workflow, "after {what}");
    }
}

/// The step list keeps the focus of egui under the menu and the list.
#[test]
fn the_queue_menu_takes_its_keys_from_the_workflow() {
    let mut rig = rig();
    rig.open_flow();
    let cancel = Arc::new(AtomicBool::new(false));
    rig.act(|app| {
        app.session.input = "draft".to_string();
        app.session.input_cursor = 5;
        app.session.is_processing = true;
        app.session.cancel_flag = Some(Arc::clone(&cancel));
        for text in ["first", "second"] {
            app.session.input_queue.push_back(QueuedInput {
                text: text.to_string(),
                image_paths: Vec::new(),
                origin: MessageOrigin::User,
            });
        }
    });
    rig.alt_2();
    rig.assert_has_the_keyboard(Role::ListBox, EDIT_STEPS_LABEL, "Alt+2");
    let queue = |rig: &Rig| {
        let entries = rig.app().session.input_queue.iter();
        entries.map(|entry| entry.text.clone()).collect::<Vec<_>>()
    };
    let draft = |rig: &Rig| {
        let session = &rig.app().session;
        (session.input.clone(), session.input_cursor)
    };
    let expected = ("draft".to_string(), 5);

    // The list, with the last row of the menu.
    rig.press_with(Modifiers::ALT, Key::Q);
    assert!(rig.app().queue_menu_open);
    for row in 1..=3 {
        rig.press(Key::ArrowDown);
        assert_eq!(rig.app().queue_menu_selected, row);
    }
    rig.press(Key::Enter);
    assert!(rig.app().queue_show_open, "the row runs");
    rig.press(Key::ArrowDown);
    rig.press(Key::Delete);
    assert_eq!(queue(&rig), ["first"]);
    assert_eq!(draft(&rig), expected, "after the list");
    rig.press(Key::Escape);
    assert!(!rig.app().queue_show_open);

    // The row that stops the turn.
    rig.press_with(Modifiers::ALT, Key::Q);
    rig.press(Key::ArrowDown);
    assert!(!cancel.load(Ordering::Relaxed));
    rig.press(Key::Enter);
    assert!(cancel.load(Ordering::Relaxed), "the row runs");
    assert!(!rig.app().queue_menu_open);
    assert_eq!(draft(&rig), expected, "after the menu");
}

#[test]
fn the_keys_of_the_tabs_can_be_changed() {
    let dir = crate::scratch_tempdir("workflow-tabs-");
    let keys = json!({ "view.transcript": "Alt+8", "view.workflow": "Ctrl+Alt+9" });
    std::fs::write(dir.path().join(KEYS), keys.to_string()).expect("write");
    let mut rig = rig_over(dir, WINDOW, Platform::Linux);
    rig.alt_2();
    assert_eq!(rig.front(), PaneId::Messages, "the old key does nothing");
    rig.press_with(CTRL | Modifiers::ALT, Key::Num9);
    assert_eq!(rig.front(), PaneId::Workflow);
    rig.settle();
    rig.assert_has_the_keyboard(Role::TextInput, NAME_LABEL, "the new key");
    rig.alt_1();
    assert_eq!(rig.front(), PaneId::Workflow, "the old key does nothing");
    rig.press_with(Modifiers::ALT, Key::Num8);
    assert_eq!(rig.front(), PaneId::Messages);
    rig.assert_prompt_has_the_keyboard("the new key");
}

#[test]
fn keys_after_a_tab_key_belong_to_that_tab() {
    let to_transcript = || Input::Press(Modifiers::ALT, Key::Num1);
    let to_workflow = || Input::Press(Modifiers::ALT, Key::Num2);
    let enter = || Input::Press(Modifiers::NONE, Key::Enter);
    let mut rig = rig();
    rig.alt_2();
    rig.settle();
    rig.alt_1();

    // Commands, so that nothing is sent anywhere if this fails. In the prompt,
    // and with a press on the transcript before.
    rig.type_text("/session list");
    for what in ["the prompt", "the transcript"] {
        if what == "the transcript" {
            rig.alt_1();
            let prompt = rig.harness.get_by_label(PROMPT_LABEL).rect();
            rig.click_at(prompt.center_top() - egui::vec2(0.0, 80.0));
            assert_eq!(rig.harness.ctx.memory(|m| m.focused()), None);
        }
        rig.in_one_frame(&[to_workflow(), enter(), enter()]);
        assert_eq!(rig.front(), PaneId::Workflow, "{what}");
        assert_eq!(rig.app().session.input, "/session list", "{what}");
        assert_eq!(rig.app().session.messages.len(), 0, "{what}");
    }

    rig.in_one_frame(&[to_transcript(), Input::Text("x")]);
    assert_eq!(rig.front(), PaneId::Messages);
    assert_eq!(rig.app().session.input, "/session listx");

    // Also what is typed before it, and there and back.
    rig.in_one_frame(&[
        Input::Text("y"),
        to_workflow(),
        Input::Text("abc"),
        to_transcript(),
        Input::Text("z"),
        to_workflow(),
        Input::Text("d"),
        Input::Press(Modifiers::NONE, Key::Backspace),
    ]);
    assert_eq!(rig.front(), PaneId::Workflow);
    assert_eq!(rig.app().session.input, "/session listxyz");
    assert_eq!(rig.new_name(), "abc");

    // The keys of the editor do not act after the person has left it.
    rig.open_flow();
    rig.click(Role::ListBoxOption, "build, command, ready");
    rig.in_one_frame(&[
        to_transcript(),
        Input::Press(Modifiers::NONE, Key::Backspace),
    ]);
    assert!(!rig.app().workflow_editor.has_unsaved_changes());
    assert_eq!(rig.app().session.input, "/session listxy");

    // Those before it all act, over more than one frame, and nothing is lost.
    rig.alt_2();
    rig.click(Role::Button, ADD_AGENT);
    rig.click(Role::Button, ADD_AGENT);
    rig.tab_to(Role::ListBox, EDIT_STEPS_LABEL);
    let steps = |rig: &Rig| {
        let document = rig.app().workflow_editor.document.as_ref();
        document.expect("open").text().matches("\"type\"").count()
    };
    let before = steps(&rig);
    rig.in_one_frame(&[
        Input::Press(Modifiers::NONE, Key::Delete),
        Input::Press(Modifiers::NONE, Key::ArrowUp),
        Input::Press(Modifiers::NONE, Key::ArrowDown),
        Input::Press(Modifiers::NONE, Key::Delete),
        to_transcript(),
        Input::Text("z"),
    ]);
    assert_eq!(steps(&rig), before - 2);
    assert_eq!(rig.app().session.input, "/session listxyz");
}

// --------------------------------------------------- sessions, and the transcript

#[test]
fn opening_a_session_brings_the_transcript_to_the_front() {
    let ways: [(&str, &dyn Fn(&mut Rig, &str)); 7] = [
        ("a press in the sidebar", &|rig, _| {
            let row = rig.session_row("First one");
            rig.click_at(row.center());
        }),
        ("a press on the session that is shown", &|rig, _| {
            let row = rig.session_row("Second one");
            rig.click_at(row.center());
        }),
        ("Ctrl+N", &|rig, _| rig.press_with(CTRL, Key::N)),
        ("the last session", &|rig, _| {
            rig.press_with(Modifiers::ALT, Key::R);
        }),
        ("/session new", &|rig, _| rig.run_covered("/session new")),
        ("/session switch", &|rig, id| {
            rig.run_covered(&format!("/session switch {id}"));
        }),
        ("the next session", &|rig, _| {
            // A control that has the keyboard keeps the arrows.
            rig.click(Role::MultilineTextInput, PROMPT_LABEL);
            rig.press_with(CTRL, Key::ArrowDown);
        }),
    ];
    for (what, open) in ways {
        let mut rig = rig();
        rig.app_mut().sidebar.visible = true;
        let first = rig.open_session("First one");
        rig.open_session("Second one");
        rig.show_sessions();
        rig.open_flow();
        rig.alt_2();
        assert_eq!(rig.front(), PaneId::Workflow, "{what}");
        open(&mut rig, &first);
        rig.harness.run_steps(5);
        assert_eq!(rig.front(), PaneId::Messages, "{what}");
        rig.assert_prompt_has_the_keyboard(what);
    }
}

#[test]
fn a_session_that_is_ready_later_does_not_take_the_keys_of_the_workflow() {
    for from in ["the step list", "the name field", "a note"] {
        let (mut rig, ..) = rig_from(from, Platform::Linux);
        rig.type_text("a");
        rig.wait_for_branch_session("one");
        assert_eq!(rig.front(), PaneId::Messages, "from {from}");
        // The rest of the word, and what would send it or change the draft.
        let messages = rig.app().session.messages.len();
        rig.type_text("bc");
        assert_eq!(rig.app().session.input, "", "from {from}");
        rig.press(Key::Space);
        rig.press(Key::Backspace);
        rig.press(Key::Enter);
        rig.press_with(CTRL, Key::Z);
        assert_eq!(rig.app().session.input, "", "from {from}");
        assert_eq!(rig.app().session.messages.len(), messages, "from {from}");

        // Another one changes nothing about that.
        rig.wait_for_branch_session("two");
        rig.type_text("d");
        assert_eq!(rig.app().session.input, "", "from {from}, again");

        // The person decides where to go on.
        match from {
            "the step list" => rig.click(Role::MultilineTextInput, PROMPT_LABEL),
            "the name field" => rig.alt_1(),
            _ => rig.press(Key::Escape),
        }
        rig.assert_prompt_has_the_keyboard(from);
    }
}

#[test]
fn from_a_session_that_is_ready_later_alt_2_leads_back() {
    let (mut rig, role, label) = rig_from("the step list", Platform::Linux);
    rig.wait_for_branch_session("one");
    rig.alt_2();
    assert_eq!(rig.front(), PaneId::Workflow);
    rig.assert_has_the_keyboard(role, label, "Alt+2");
}

#[test]
fn a_session_that_is_ready_later_gives_the_prompt_the_keyboard_otherwise() {
    for from in ["the prompt", "nothing"] {
        let mut rig = rig();
        rig.open_flow();
        rig.alt_2();
        if from == "the prompt" {
            rig.click(Role::MultilineTextInput, PROMPT_LABEL);
        } else {
            rig.press(Key::Escape);
        }
        rig.wait_for_branch_session("one");
        assert_eq!(rig.front(), PaneId::Messages, "from {from}");
        rig.assert_prompt_has_the_keyboard(from);
    }
}

#[test]
fn a_session_that_is_ready_later_leaves_a_moved_workflow_the_keyboard() {
    let mut rig = rig_with(WINDOW, Platform::Linux, Some(&beside()));
    rig.open_flow();
    rig.alt_2();
    rig.wait_for_branch_session("one");
    rig.assert_has_the_keyboard(Role::ListBox, EDIT_STEPS_LABEL, "the session");
}

#[test]
fn a_dialog_over_a_session_that_is_ready_later_keeps_the_keyboard() {
    let (mut rig, ..) = rig_from("the step list", Platform::Linux);
    rig.press_with(CTRL, Key::P);
    assert!(rig.app().palette.is_some());
    rig.wait_for_branch_session("one");
    rig.type_text("fit");
    let typed = rig.app().palette.as_ref().map(|it| it.query.clone());
    assert_eq!(typed.as_deref(), Some("fit"));
    rig.press(Key::Escape);
    assert!(rig.app().palette.is_none());
    rig.type_text("x");
    assert_eq!(rig.app().session.input, "", "after the dialog");
}

#[test]
fn nothing_else_brings_the_transcript_to_the_front() {
    let mut rig = rig();
    rig.app_mut().sidebar.visible = true;
    rig.open_session("First one");
    rig.open_session("Second one");
    rig.open_flow();
    for command in ["/session list", "/session switch missing"] {
        rig.run_covered(command);
        assert_eq!(rig.front(), PaneId::Workflow, "{command}");
    }
    let status = rig.app().status.clone();
    assert!(
        status.contains(&status_text::session_unmatched("missing")),
        "{status}"
    );
    assert!(rig.is_shown(&status), "the error is seen");

    // To move through the sidebar opens nothing, and it keeps the keyboard when
    // the next session is opened from there.
    rig.press_with(Modifiers::ALT, Key::S);
    rig.press(Key::ArrowDown);
    rig.press(Key::ArrowUp);
    assert_eq!(rig.front(), PaneId::Workflow, "the arrows");
    assert!(rig.app().sidebar.focused);
    rig.press_with(CTRL, Key::ArrowDown);
    assert_eq!(rig.front(), PaneId::Messages);
    assert!(rig.app().sidebar.focused, "as before");

    // A prompt. While a turn is running it only waits.
    let app = rig.app_mut();
    app.session.is_processing = true;
    app.session.selected_model = Some("test/model".to_string());
    app.configured_provider = Some(ConfiguredProvider {
        id: "test".to_string(),
        name: "Test".to_string(),
        source: ProviderSource::Database,
    });
    rig.run_covered("hello");
    assert_eq!(rig.app().session.input_queue.len(), 1);
    assert_eq!(rig.front(), PaneId::Workflow, "a prompt");
}

#[test]
fn a_session_opens_beside_a_moved_workflow() {
    let mut rig = rig_with(WINDOW, Platform::Linux, Some(&beside()));
    rig.alt_2();
    let before = rig.harness.state().layout().clone();
    rig.press_with(CTRL, Key::N);
    rig.harness.run_steps(5);
    assert_eq!(rig.harness.state().layout(), &before);
    rig.assert_prompt_has_the_keyboard("Ctrl+N");
}

#[test]
fn commands_open_the_right_side_of_the_tab() {
    let mut rig = rig();
    rig.store_run("run-a");
    for (command, side, role, label) in [
        (
            "/workflow edit flow",
            WorkflowSide::Edit,
            Role::ListBox,
            EDIT_STEPS_LABEL,
        ),
        (
            "/workflow view",
            WorkflowSide::Run,
            Role::ListBox,
            RUN_STEPS_LABEL,
        ),
        (
            "/workflow new demo",
            WorkflowSide::Edit,
            Role::ListBox,
            EDIT_STEPS_LABEL,
        ),
        (
            "/workflow run flow",
            WorkflowSide::Run,
            Role::ListBox,
            RUN_STEPS_LABEL,
        ),
    ] {
        rig.run_command(command);
        assert_eq!(rig.front(), PaneId::Workflow, "{command}");
        assert_eq!(rig.app().workflow_side, side, "{command}");
        rig.assert_has_the_keyboard(role, label, command);
    }
}

// ------------------------------------------------------------------- the sides

#[test]
fn edit_and_run_keep_their_state() {
    let mut rig = rig();
    rig.store_run("run-a");
    rig.open_run("run-a");
    rig.open_flow();
    rig.click(Role::Button, ADD_AGENT);
    let agent = Selection::Step("agent-1".to_string());
    let selection = |rig: &Rig| {
        let document = rig.app().workflow_editor.document.as_ref();
        document.map(|document| document.selection().clone())
    };
    assert_eq!(selection(&rig), Some(agent.clone()));

    rig.click(Role::RadioButton, RUN);
    assert_eq!(rig.app().workflow_side, WorkflowSide::Run);
    assert_eq!(rig.shown_run(), Some("run-a"));
    rig.assert_has_the_keyboard(Role::ListBox, RUN_STEPS_LABEL, "a click on Run");
    rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
    rig.type_text("looks good");

    // By keyboard; the switch keeps the focus.
    rig.tab_to(Role::RadioButton, EDIT);
    rig.press(Key::Space);
    assert_eq!(rig.app().workflow_side, WorkflowSide::Edit);
    rig.assert_has_the_keyboard(Role::RadioButton, EDIT, "Space on Edit");
    assert_eq!(selection(&rig), Some(agent.clone()));
    assert!(rig.app().workflow_editor.has_unsaved_changes());

    // The transcript in between changes nothing either.
    rig.alt_1();
    rig.alt_2();
    assert_eq!(rig.app().workflow_side, WorkflowSide::Edit);
    assert_eq!(selection(&rig), Some(agent));
    rig.click(Role::RadioButton, RUN);
    assert_eq!(rig.app().workflow_pane.note, "looks good");
    assert_eq!(rig.app().workflow_pane.selected_step(), Some("accept"));
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn the_switch_and_close_do_not_jump() {
    for size in [WINDOW, NARROW] {
        let mut rig = rig_with(size, Platform::Linux, None);
        rig.store_run("run-a");
        rig.open_run("run-a");
        let on_run = rig.rect(Role::RadioButton, EDIT);
        rig.click(Role::RadioButton, EDIT);
        rig.open_flow();
        let on_edit = rig.rect(Role::RadioButton, EDIT);
        assert!(
            (on_run.top() - on_edit.top()).abs() < 1.0,
            "{on_run} {on_edit}"
        );
        assert!((on_run.right() - on_edit.right()).abs() < 30.0);
    }
}

/// Its label stands on its upper edge, and the focus ring around it.
#[test]
fn a_field_that_is_reached_by_keyboard_is_whole() {
    let mut rig = rig_with(NARROW, Platform::Linux, None);
    rig.store_run("run-a");
    rig.open_run("run-a");
    let at_the_top = rig.rect(Role::ComboBox, RUN_LABEL).top();
    rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
    rig.harness.run_steps(30);
    assert!(rig.rect(Role::ComboBox, RUN_LABEL).top() < at_the_top - 50.0);
    rig.tab_to(Role::ComboBox, RUN_LABEL);
    rig.harness.run_steps(30);
    let top = rig.rect(Role::ComboBox, RUN_LABEL).top();
    assert!(at_the_top - top < 2.0, "{at_the_top} {top}");
}

#[test]
fn no_active_workflow_is_said_in_the_middle() {
    assert_eq!(NO_ACTIVE_WORKFLOW, "No active workflow");
    for size in [WINDOW, NARROW] {
        let mut rig = rig_with(size, Platform::Linux, None);
        rig.store_run("ended");
        rig.end_run("ended");
        rig.click(Role::Tab, "Workflow");
        for side in [EDIT, RUN] {
            rig.click(Role::RadioButton, side);
            rig.settle();
            let said = rig.harness.get_by_label(NO_ACTIVE_WORKFLOW).rect();
            // It fills the window between its strip and the prompt.
            let strip = rig.rect(Role::Tab, "Workflow").bottom();
            let prompt = rig.rect(Role::MultilineTextInput, PROMPT_LABEL).top();
            let middle = Pos2::new(size.x / 2.0, f32::midpoint(strip, prompt));
            let off = said.center() - middle;
            assert!(off.x.abs() < 12.0 && off.y.abs() < 20.0, "{side}: {off}");
            if side == EDIT {
                let field = rig.rect(Role::TextInput, NAME_LABEL);
                assert!(field.top() > said.bottom(), "what can be opened is below");
            } else {
                let picker = rig.rect(Role::ComboBox, RUN_LABEL);
                assert!(picker.bottom() < said.top(), "the earlier runs are above");
            }
        }
    }
}

#[test]
fn a_finished_run_is_not_active_until_chosen() {
    let mut rig = rig();
    rig.store_run("ended");
    rig.end_run("ended");
    rig.click(Role::Tab, "Workflow");
    rig.click(Role::RadioButton, RUN);
    rig.settle();
    assert_eq!(rig.shown_run(), None);
    assert!(rig.is_shown(NO_ACTIVE_WORKFLOW));
    rig.assert_has_the_keyboard(Role::ComboBox, RUN_LABEL, "a click on Run");
    rig.press(Key::Escape);

    rig.click(Role::ComboBox, RUN_LABEL);
    rig.click(Role::MenuItem, "flow ended, completed");
    rig.settle();
    assert_eq!(rig.shown_run(), Some("ended"));
    assert!(!rig.is_shown(NO_ACTIVE_WORKFLOW));
    assert_eq!(rig.app().session.input, "");

    // One in progress is shown unasked, and stays when it ends.
    drop(rig);
    let mut rig = self::rig();
    rig.store_run("live");
    rig.alt_2();
    rig.click(Role::RadioButton, RUN);
    rig.settle();
    assert_eq!(rig.shown_run(), Some("live"));
    rig.end_run("live");
    rig.app_mut().workflow_pane.read_at = None;
    rig.step_until("the end is seen", |app| {
        let run = app.workflow_pane.run.as_ref();
        run.is_some_and(|run| run.report.status.as_str() == "completed")
    });
    assert!(!rig.is_shown(NO_ACTIVE_WORKFLOW));
}

#[test]
fn close_closes_the_file_and_not_the_tab() {
    let mut rig = rig();
    rig.open_flow();
    rig.click(Role::Button, CLOSE);
    rig.settle();
    assert_eq!(rig.front(), PaneId::Workflow);
    assert!(rig.app().workflow_editor.document.is_none());
    assert!(rig.is_shown(NO_ACTIVE_WORKFLOW) && rig.is_shown("flow"));
    rig.assert_has_the_keyboard(Role::TextInput, NAME_LABEL, "Close");

    rig.open_flow();
    rig.click(Role::Button, ADD_AGENT);
    rig.click(Role::Button, CLOSE);
    assert!(rig.app().workflow_editor.question.is_some(), "it asks");
    assert!(rig.app().workflow_editor.document.is_some());
    assert_eq!(rig.front(), PaneId::Workflow);
}

// ------------------------------------------------------- moved out, and covered

#[test]
fn the_tab_can_be_moved_out_and_stays_there() {
    let (panel, anchor) = (PaneId::Workflow, PaneId::Messages);
    let placement = Placement::Split(Zone::Right);
    let rect = [300.0, 200.0, 700.0, 500.0];
    for (what, action) in [
        ("a window", Action::Float { panel, rect }),
        (
            "beside",
            Action::Move {
                panel,
                anchor,
                placement,
            },
        ),
    ] {
        let mut rig = rig_with(WINDOW, Platform::Linux, Some(&layout_after(action)));
        rig.open_flow();
        rig.alt_1();
        for pane in [PaneId::Messages, PaneId::Workflow] {
            assert_eq!(rig.state_of(pane), PanelState::Front, "{what}: {pane:?}");
        }
        rig.assert_prompt_has_the_keyboard(what);
        rig.alt_2();
        rig.assert_has_the_keyboard(Role::ListBox, EDIT_STEPS_LABEL, what);
        for _ in 0..2 {
            rig.alt_1();
            rig.alt_2();
        }
        rig.assert_has_the_keyboard(Role::ListBox, EDIT_STEPS_LABEL, what);
        assert!(rig.is_shown("Messages"), "{what}: both can be seen");

        // After a restart it is where it was.
        let place = |rig: &Rig| {
            let layout = rig.harness.state().layout();
            layout.location(&PaneId::Workflow).expect("in the layout")
        };
        let before = place(&rig);
        // The guard of the configuration is taken again.
        let Rig {
            runtime,
            harness,
            dir,
            _config: config,
        } = rig;
        drop((harness, runtime, config));
        let rig = rig_over(dir, WINDOW, Platform::Linux);
        assert_eq!(place(&rig), before, "{what}");
        assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    }
}

#[test]
fn a_minimized_window_comes_back_with_alt_2() {
    let mut layout = layout_after(Action::Float {
        panel: PaneId::Workflow,
        rect: [300.0, 200.0, 700.0, 500.0],
    });
    layout.floating[0].minimized = true;
    let mut rig = rig_with(WINDOW, Platform::Linux, Some(&layout));
    assert_ne!(rig.state_of(PaneId::Workflow), PanelState::Front);
    rig.alt_2();
    rig.settle();
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    rig.assert_has_the_keyboard(Role::TextInput, NAME_LABEL, "Alt+2");
}

#[test]
fn a_covered_tab_reads_nothing_and_takes_no_key() {
    let mut rig = rig();
    rig.store_run("run-a");
    rig.harness.run_steps(10);
    assert!(rig.app().workflow_pane.read_at.is_none(), "never shown");
    rig.open_run("run-a");
    rig.open_flow();
    rig.click(Role::Button, ADD_AGENT);
    let text = |rig: &Rig| {
        let document = rig.app().workflow_editor.document.as_ref();
        document.expect("open").text().to_string()
    };
    let before = text(&rig);

    // The other side covers the run as well.
    for covers in ["the editor", "the transcript"] {
        if covers == "the transcript" {
            rig.open_run("run-a");
            rig.alt_1();
        }
        rig.app_mut().workflow_pane.read_at = None;
        rig.harness.run_steps(10);
        assert!(rig.app().workflow_pane.read_at.is_none(), "under {covers}");
        assert!(!rig.app().workflow_pane.shown, "under {covers}");
    }
    // Its keys act on the step that is selected, but only there.
    rig.app_mut().workflow_side = WorkflowSide::Edit;
    let selected = Selection::Step("agent-1".to_string());
    let document = rig.app().workflow_editor.document.as_ref();
    assert_eq!(document.expect("open").selection(), &selected);
    rig.press(Key::Delete);
    rig.press(Key::Backspace);
    rig.press_with(CTRL, Key::Z);
    rig.press_with(CTRL, Key::S);
    rig.type_text("x");
    assert_eq!(text(&rig), before);
    assert!(rig.app().workflow_editor.has_unsaved_changes());
    assert!(rig.app().session.input.contains('x'));
    // They are the prompt's now, also the one to undo.
    rig.harness.run_steps(120);
    rig.type_text("y");
    let typed = rig.app().session.input.clone();
    rig.press_with(CTRL, Key::Z);
    assert_ne!(rig.app().session.input, typed);
    assert_eq!(text(&rig), before);
}

#[test]
fn alt_2_brings_the_window_of_the_tab_before_the_others() {
    let mut layout = default_layout();
    for panel in [PaneId::Workflow, PaneId::Diff] {
        let rect = [300.0, 200.0, 700.0, 500.0];
        layout
            .apply(Action::Float { panel, rect })
            .expect("a valid action");
    }
    let mut rig = rig_with(WINDOW, Platform::Linux, Some(&layout));
    rig.app_mut().diff_pane.shown = true;
    rig.settle();
    assert_eq!(rig.state_of(PaneId::Diff), PanelState::Front);
    let on_top = |rig: &Rig| rig.harness.ctx.layer_id_at(Pos2::new(650.0, 450.0));
    let diff = on_top(&rig);
    rig.alt_2();
    rig.settle();
    assert_ne!(on_top(&rig), diff);
}

// ------------------------------------------------------------- what waits, and
// the transcript under the other tab

#[test]
fn a_question_under_the_other_tab_is_said_in_its_title() {
    let mut rig = rig();
    rig.alt_2();
    assert!(rig.harness.query_by_label("Transcript").is_some());
    let session = rig.app().session.session_id.clone().unwrap_or_default();
    let question = PendingQuestion::new(QuestionRequest {
        id: "q".to_string(),
        session_id: session,
        question: "Which one?".to_string(),
        options: vec!["This".to_string(), "That".to_string()],
        default_index: Some(0),
        expire_at_ms: None,
        secret: false,
    });
    rig.app_mut().session.questions.push(question);
    rig.harness.run_steps(3);
    assert_eq!(
        rig.front(),
        PaneId::Workflow,
        "it does not switch by itself"
    );
    rig.click(Role::Tab, "Transcript (answer needed)");
    assert!(rig.is_shown("Which one?"));
    assert!(rig.is_shown("Transcript"), "it is in sight");
}

#[test]
fn a_plan_under_the_other_tab_is_said_in_its_title() {
    let mut rig = rig();
    rig.alt_2();
    rig.app_mut().session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "Read the code".to_string(),
        anchor: None,
    });
    rig.harness.run_steps(3);
    assert_eq!(rig.front(), PaneId::Workflow);
    rig.click(Role::Tab, "Transcript (answer needed)");
    assert!(rig.is_shown(PLAN_WAITING_LABEL));
    assert!(rig.is_shown("Transcript"), "it is in sight");
}

#[test]
fn the_research_chip_brings_the_transcript_to_the_front() {
    let mut rig = rig();
    let shown = rig.open_session("First one");
    let run = |session: &str| {
        let mut run = ResearchProgress::new("chip-run", "a topic");
        run.session_id = Some(session.to_string());
        run.apply(SessionPhase::Setup, StepStatus::Done, "ready");
        run.apply(SessionPhase::Web, StepStatus::Started, "web_phase_start");
        run
    };
    let card = "Codemason Research Tool: chip-run";
    let text = run(&shown).render();
    rig.act(|app| app.append_assistant_text(&text));
    rig.add_messages(20);
    // The run of a session that is gone, and then of the one that is shown.
    for (session, front) in [("missing", PaneId::Workflow), (&*shown, PaneId::Messages)] {
        rig.app_mut().research_progress = vec![run(session)];
        rig.alt_2();
        let chips = rig.harness.query_all_by_label_contains("Research: ");
        let chip = chips.last().expect("the chip").rect();
        rig.click_at(chip.center());
        rig.harness.run_steps(10);
        assert_eq!(rig.front(), front, "the run of {session}");
        let status = rig.app().status.clone();
        let is_error = status.contains(&status_text::session_not_found("missing"));
        assert_eq!(is_error, session == "missing", "{status}");
        assert_eq!(rig.is_shown(card), front == PaneId::Messages);
        rig.app_mut().status.clear();
    }
}

#[test]
fn a_question_of_the_editor_is_said_in_its_title() {
    let mut rig = rig();
    rig.open_flow();
    rig.click(Role::Button, ADD_AGENT);
    rig.click(Role::Button, CLOSE);
    assert!(rig.is_shown("Workflow"));
    // The question covers the tabs, but a session can still get in front.
    rig.act(|app| app.open_new_session().expect("a session"));
    rig.harness.run_steps(3);
    assert!(rig.is_shown("Workflow (answer needed)"));
}

#[test]
fn a_covered_transcript_keeps_its_place() {
    let mut rig = rig();
    rig.add_messages(30);
    let last = |rig: &Rig| rig.messages_in_sight().last().cloned();
    assert_eq!(last(&rig).as_deref(), Some("Message 29"));

    // At the end it goes on following what arrives.
    rig.alt_2();
    rig.add_messages(10);
    rig.alt_1();
    rig.harness.run_steps(10);
    assert_eq!(last(&rig).as_deref(), Some("Message 39"));

    // Elsewhere it stays there.
    let at = rig.rect(Role::Log, "Messages").center();
    rig.harness.hover_at(at);
    for _ in 0..5 {
        rig.harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        rig.harness.run_steps(20);
    }
    let before = rig.messages_in_sight();
    assert!(!before.contains(&"Message 39".to_string()), "{before:?}");
    rig.alt_2();
    rig.add_messages(5);
    rig.alt_1();
    rig.harness.run_steps(10);
    assert_eq!(rig.messages_in_sight(), before);

    // To jump to the end shows it.
    rig.alt_2();
    codemason_gui::panels::messages::scroll_to_bottom(&rig.harness.ctx);
    rig.harness.run_steps(10);
    assert_eq!(rig.front(), PaneId::Messages);
    assert_eq!(last(&rig).as_deref(), Some("Message 44"));
}

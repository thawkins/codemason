//! The Transcript and Workflow tabs in the window: which one is in front, who
//! has the keyboard, and what each side of the Workflow tab keeps and reads.
//!
//! Every test drives the whole window with presses and clicks, over a project
//! folder of its own. A stored run is owned by another process that is alive.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::Shell;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::keys::default_keymap;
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

/// The process that owns the stored runs.
const OWNER: &str = "other";

/// A running window over a project folder of its own.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    dir: tempfile::TempDir,
    _config: support::ScratchGlobalConfig,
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

/// The file with the layout of the window over the project in `dir`.
fn layout_file(dir: &Path) -> PathBuf {
    dir.join("gui-layout.json")
}

fn rig_over(dir: tempfile::TempDir, size: Vec2, platform: Platform) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let config = support::scratch_global_config("{}");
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
    let shell = Shell::new(app)
        .with_layout_file(layout_file(dir.path()))
        .with_keymap(default_keymap(platform))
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
        rig.alt_2();
        assert_eq!(rig.front(), PaneId::Workflow, "after {what}");
    }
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
    rig.press(Key::Delete);
    rig.press(Key::Backspace);
    rig.press_with(CTRL, Key::Z);
    rig.press_with(CTRL, Key::S);
    rig.type_text("x");
    assert_eq!(text(&rig), before);
    assert!(rig.app().workflow_editor.has_unsaved_changes());
    assert!(rig.app().session.input.contains('x'));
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
fn a_question_of_the_editor_is_said_in_its_title() {
    let mut rig = rig();
    rig.open_flow();
    rig.click(Role::Button, ADD_AGENT);
    rig.click(Role::Button, CLOSE);
    assert!(rig.is_shown("Workflow"));
    rig.click(Role::Tab, "Transcript");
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

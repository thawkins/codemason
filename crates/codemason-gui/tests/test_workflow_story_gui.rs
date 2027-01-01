//! One person's work with the workflow editor from beginning to end, in the
//! whole window: make a workflow, run it and approve it, get along with someone
//! who changes the file, and quit. Once with the mouse, once by keyboard alone.
//!
//! The other tests of the editor each begin with a fresh window. This one finds
//! what goes wrong only after something else was done before. It runs the real
//! command of the workflow, after giving permission for it, and uses no model.

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::App;
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dialogs::confirm::{QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE};
use codemason_gui::dialogs::permission::ALLOW;
use codemason_gui::dialogs::workflow_editor as question;
use codemason_gui::dock::PaneId;
use codemason_gui::panels::workflow::{APPROVE, STEPS_LABEL as RUN_STEPS_LABEL};
use codemason_gui::panels::workflow_editor::settings::{ADD_LINK, COMMAND, MESSAGE, TIMEOUT};
use codemason_gui::panels::workflow_editor::{
    ADD_APPROVAL, ADD_COMMAND, CREATE, NAME_LABEL, REDO, RUN, SAVE, STEPS_LABEL, UNDO,
};
use codemason_gui::panels::workflow_tab::EDIT;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::test_workflow_editor_gui::{CTRL, Rig, rig_with_events};

/// The name of the workflow.
const NAME: &str = "demo";

/// A person at the window.
struct Person {
    rig: Rig,
    /// Whether they use the mouse for all but typing.
    by_mouse: bool,
}

impl Person {
    /// The control with this role and label, if it can be used. A question can
    /// have a button of the same name as the pane behind it.
    fn usable<'a>(&'a self, role: Role, label: &'a str) -> Option<egui_kittest::Node<'a>> {
        let mut nodes = self.rig.harness.query_all_by_role_and_label(role, label);
        nodes.find(|node| !node.accesskit_node().is_disabled())
    }

    /// Where the control with this role and label is.
    fn place(&self, role: Role, label: &str) -> Rect {
        let node = self.usable(role, label);
        node.unwrap_or_else(|| panic!("{label} cannot be used"))
            .rect()
    }

    /// Goes to a control: with a click on it, or with Tab.
    fn go_to(&mut self, role: Role, label: &str) {
        if !self.by_mouse {
            self.rig.tab_to(role, label);
            return;
        }
        self.place(role, label);
        if let Some(node) = self.usable(role, label) {
            node.scroll_to_me();
        }
        self.rig.harness.run_steps(20);
        let at = self.place(role, label).center();
        self.rig.press_at(at);
    }

    /// Uses a control: with a click, or with Tab and Enter.
    fn choose(&mut self, role: Role, label: &str) {
        self.go_to(role, label);
        if !self.by_mouse {
            self.rig.press(Key::Enter);
        }
        self.rig.harness.run_steps(3);
    }

    /// Uses a button.
    fn click(&mut self, label: &str) {
        self.choose(Role::Button, label);
    }

    /// Selects a step: a click on its card, or the arrows in the list.
    fn select(&mut self, id: &str, card: &str) {
        if self.by_mouse {
            self.go_to(Role::Button, card);
        } else {
            self.go_to(Role::ListBox, STEPS_LABEL);
            self.rig.press(Key::Home);
            let at = self.rig.steps().iter().position(|it| *it == id);
            // The first row is the workflow itself.
            for _ in 0..=at.expect("the step") {
                self.rig.press(Key::ArrowDown);
            }
        }
        assert_eq!(self.rig.selected(), &Selection::Step(id.to_string()));
    }

    /// Types `text` in a field of the settings, in the place of what it holds.
    fn fill(&mut self, role: Role, label: &str, text: &str) {
        self.go_to(role, label);
        self.rig.press_with(CTRL, Key::A);
        self.rig.type_text(text);
    }

    /// Types the command of the step `command-1`.
    fn command(&mut self, text: &str) {
        self.select("command-1", "command-1, command, ready");
        self.fill(Role::MultilineTextInput, COMMAND, text);
    }

    /// Asks to save.
    fn ask_to_save(&mut self) {
        if self.by_mouse {
            self.click(SAVE);
        } else {
            self.rig.press_with(CTRL, Key::S);
        }
        self.rig.settle();
    }

    /// Saves, and checks that the file holds what the editor shows.
    ///
    /// # Returns
    ///
    /// The file.
    fn save(&mut self) -> String {
        self.ask_to_save();
        self.assert_saved();
        self.on_disk()
    }

    fn assert_saved(&self) {
        assert_eq!(self.rig.app().workflow_editor.error, None);
        assert!(!self.rig.is_unsaved());
        assert_eq!(self.on_disk(), self.rig.document().text());
    }

    fn on_disk(&self) -> String {
        std::fs::read_to_string(self.rig.path(NAME)).expect("the file")
    }

    fn is_asked(&self, title: &str) -> bool {
        self.usable(Role::Dialog, title).is_some()
    }

    /// Answers a question of the editor.
    fn answer(&mut self, title: &str, button: &str) {
        assert!(self.is_asked(title), "{title}");
        self.click(button);
        self.rig.settle();
        assert!(!self.is_asked(title), "{title}");
    }

    /// Goes to the transcript or to the workflow.
    fn go_to_tab(&mut self, pane: PaneId) {
        let (name, key) = if pane == PaneId::Workflow {
            ("Workflow", Key::Num2)
        } else {
            ("Transcript", Key::Num1)
        };
        if self.by_mouse {
            let is_it = |label: String| label.starts_with(name);
            let at = {
                let mut tabs = self.rig.harness.query_all_by_role(Role::Tab);
                let tab = tabs.find(|tab| tab.accesskit_node().label().is_some_and(is_it));
                tab.expect("the tab").rect().center()
            };
            self.rig.press_at(at);
        } else {
            self.rig.press_with(Modifiers::ALT, key);
        }
        let layout = self.rig.harness.state().layout();
        assert_eq!(layout.panel_state(&pane), PanelState::Front);
    }

    fn undo(&mut self) {
        if self.by_mouse {
            self.click(UNDO);
        } else {
            self.rig.press_with(CTRL, Key::Z);
        }
    }

    fn redo(&mut self) {
        if self.by_mouse {
            self.click(REDO);
        } else {
            self.rig.press_with(CTRL, Key::Y);
        }
    }

    /// Asks to quit: with the button of the window, or with the command.
    fn ask_to_quit(&mut self) {
        if self.by_mouse {
            let viewports = &mut self.rig.harness.input_mut().viewports;
            let window = viewports.entry(egui::ViewportId::ROOT).or_default();
            window.events.push(egui::ViewportEvent::Close);
            self.rig.harness.run_steps(3);
        } else {
            self.type_in_prompt("/quit");
        }
        self.rig.harness.run_steps(3);
    }

    /// Goes to the prompt by keyboard and runs a command there.
    fn type_in_prompt(&mut self, command: &str) {
        self.go_to_tab(PaneId::Messages);
        self.rig.type_text(command);
        // The first Enter can belong to the completion of the command.
        for _ in 0..2 {
            if !self.rig.app().session.input.is_empty() {
                self.rig.press(Key::Enter);
            }
        }
        assert_eq!(self.rig.app().session.input, "", "{command}");
    }

    /// Answers whether to quit.
    fn answer_quit(&mut self, button: &str) {
        assert!(self.is_asked(QUIT_CONFIRM_TITLE));
        if self.by_mouse {
            self.click(button);
        } else {
            // `Cancel` is chosen at first.
            if button == QUIT_ACTION {
                self.rig.press(Key::ArrowRight);
            }
            self.rig.press(Key::Enter);
        }
        assert!(!self.is_asked(QUIT_CONFIRM_TITLE));
    }

    /// How the run on screen stands.
    fn run_status(app: &App) -> Option<DisplayStatus> {
        let run = app.workflow_pane.run.as_ref()?;
        Some(run.report.status)
    }
}

/// Checks that `after` is `before` with `is` in the place of `was`, which is in
/// it once.
fn assert_only_change(before: &str, after: &str, was: &str, is: &str) {
    assert_eq!(before.matches(was).count(), 1, "{was} in {before}");
    assert_eq!(after, before.replacen(was, is, 1));
}

/// What was put into `before` to make `after`, which has all of `before`.
fn only_insertion<'a>(before: &str, after: &'a str) -> &'a str {
    let same = before.bytes().zip(after.bytes());
    let start = same.take_while(|(a, b)| a == b).count();
    let added = &after[start..start + after.len() - before.len()];
    assert_eq!(after.replacen(added, "", 1), before);
    added
}

fn work_with_a_workflow(by_mouse: bool) {
    let rig = rig_with_events();
    let mut me = Person { rig, by_mouse };

    // Make it.
    if by_mouse {
        me.go_to_tab(PaneId::Workflow);
        me.rig.settle();
        me.go_to(Role::TextInput, NAME_LABEL);
        me.rig.type_text(NAME);
        me.click(CREATE);
    } else {
        me.type_in_prompt(&format!("/workflow new {NAME}"));
    }
    me.rig.step_until("the editor opens", |app| {
        app.workflow_editor.document.is_some()
    });
    me.rig.settle();
    me.click(ADD_COMMAND);
    me.click(ADD_APPROVAL);
    assert!(!me.rig.path(NAME).exists(), "nothing before the first save");

    // Say what the steps do, and connect them.
    me.select("approval-1", "approval-1, approval, 1 warning");
    me.fill(Role::MultilineTextInput, MESSAGE, "Release it?");
    me.select("command-1", "command-1, command, 1 warning");
    me.fill(Role::MultilineTextInput, COMMAND, "echo one > said.txt");
    if by_mouse {
        let exit = me.rig.harness.get_by_label("done, exit").rect().center();
        let to = me
            .place(Role::Button, "approval-1, approval, ready")
            .center();
        me.rig.drag(exit, to);
        me.rig.harness.drop_at(to);
        me.rig.harness.run_steps(3);
    } else {
        me.click(ADD_LINK);
    }
    let first = me.save();
    let links = &me.rig.document().workflow().links;
    assert_eq!(links.len(), 1);
    assert_eq!(
        (&*links[0].from, &*links[0].to),
        ("command-1", "approval-1")
    );

    // Change a value, and add one.
    me.command("echo two > said.txt");
    let second = me.save();
    assert_only_change(
        &first,
        &second,
        "echo one > said.txt",
        "echo two > said.txt",
    );
    me.fill(Role::TextInput, TIMEOUT, "30");
    let third = me.save();
    let added = only_insertion(&second, &third);
    assert_eq!(
        added.matches(char::is_alphanumeric).count(),
        "timeoutsecs30".len()
    );
    assert!(added.contains(r#""timeout_secs": 30"#), "{added}");

    // Run it: nothing starts before Start, nor the command before the permission.
    me.click(RUN);
    me.rig.settle();
    assert!(me.rig.is_shown("echo two > said.txt") && me.rig.is_shown("Release it?"));
    let runs = |me: &Person| me.rig.app().storage.workflow_runs(10).expect("runs");
    assert_eq!(runs(&me), []);
    me.answer(question::START_TITLE, question::START);
    me.rig.step_until("the permission is asked", |app| {
        !app.session.permission_queue.is_empty()
    });
    assert_eq!(me.rig.app().workflow_side, WorkflowSide::Run);
    // The card of the request is over the run, which covers the transcript.
    me.rig.settle();
    assert!(
        me.rig
            .harness
            .query_by_role_and_label(Role::Button, ALLOW)
            .is_some()
    );
    assert!(
        me.rig.is_shown("echo two > said.txt"),
        "what the permission is for"
    );
    let file = me.rig.path(NAME);
    let said = file
        .ancestors()
        .nth(3)
        .expect("the project")
        .join("said.txt");
    assert!(!said.exists(), "it waits for the permission");
    // It takes no answer at first.
    let delay = std::time::Duration::from_secs(1);
    me.rig
        .act(|app| app.advance_permission_clock_for_tests(delay));
    me.rig.harness.run_steps(2);
    if by_mouse {
        me.click(ALLOW);
    } else {
        me.rig
            .harness
            .input_mut()
            .events
            .push(Event::Text("y".into()));
        me.rig.press(Key::Y);
    }

    // Watch it, look at the transcript meanwhile, and approve.
    me.rig.step_until("it waits for the approval", |app| {
        Person::run_status(app) == Some(DisplayStatus::Waiting)
    });
    me.go_to_tab(PaneId::Messages);
    me.go_to_tab(PaneId::Workflow);
    me.rig.harness.run_steps(20);
    assert!(me.rig.is_shown("command-1, command, done"));
    let said = std::fs::read_to_string(said).expect("the command has run");
    assert_eq!(said, "two\n");
    if by_mouse {
        me.click("approval-1, approval, waiting");
    } else {
        me.go_to(Role::ListBox, RUN_STEPS_LABEL);
        me.rig.press(Key::End);
    }
    assert!(me.rig.is_shown("Release it?"));
    me.click(APPROVE);
    me.rig.step_until("the run ends", |app| {
        Person::run_status(app) == Some(DisplayStatus::Completed)
    });
    assert_eq!(runs(&me).len(), 1);
    assert_eq!(runs(&me)[0].source, third, "it ran what was on screen");
    assert_eq!(me.on_disk(), third, "a run writes no workflow file");

    // Someone else writes the file in their own way.
    me.choose(Role::RadioButton, EDIT);
    me.command("echo three > said.txt");
    let theirs = third
        .replacen("Release it?", "Ship it?", 1)
        .replacen(": ", "  :  ", 3)
        .replace('\n', "\r\n");
    me.rig.write(NAME, &theirs);
    me.ask_to_save();
    assert!(me.is_asked(question::CHANGED_TITLE));
    let shows = |me: &Person, part: &str| {
        let mut nodes = me.rig.harness.query_all_by_label_contains(part);
        nodes.next().is_some()
    };
    assert!(shows(&me, "Ship it?") && shows(&me, "echo three > said.txt"));
    me.answer(question::CHANGED_TITLE, question::CANCEL);
    assert_eq!(me.on_disk(), theirs);
    assert!(me.rig.is_unsaved());
    let mine = me.rig.document().text().to_string();

    // Take theirs, look at mine again, and go on with theirs.
    me.ask_to_save();
    me.answer(question::CHANGED_TITLE, question::LOAD_FROM_DISK);
    assert_eq!(me.rig.document().text(), theirs);
    me.assert_saved();
    me.undo();
    assert_eq!(me.rig.document().text(), mine);
    me.redo();
    assert_eq!(me.rig.document().text(), theirs);
    me.command("echo four > said.txt");
    let fourth = me.save();
    assert_only_change(
        &theirs,
        &fourth,
        "echo two > said.txt",
        "echo four > said.txt",
    );

    // They do it again. This time mine wins.
    me.rig.write(NAME, &theirs);
    me.command("echo five > said.txt");
    let mine = me.rig.document().text().to_string();
    me.ask_to_save();
    me.answer(question::CHANGED_TITLE, question::OVERWRITE);
    me.assert_saved();
    assert_eq!(me.on_disk(), mine);
    assert_only_change(
        &fourth,
        &mine,
        "echo four > said.txt",
        "echo five > said.txt",
    );

    // Back past what was saved, and forward again.
    me.undo();
    assert_eq!(me.rig.document().text(), fourth);
    assert!(me.rig.is_unsaved());
    me.redo();
    assert_eq!(me.rig.document().text(), mine);
    assert!(!me.rig.is_unsaved(), "it is what the file holds");

    // Quit, but not yet.
    me.command("echo six > said.txt");
    let last = me.rig.document().text().to_string();
    for answers in [&[question::CANCEL][..], &[question::DISCARD, QUIT_CANCEL]] {
        me.ask_to_quit();
        me.answer(question::UNSAVED_TITLE, answers[0]);
        if answers.len() > 1 {
            me.answer_quit(answers[1]);
        }
        assert!(me.rig.app().is_running);
        assert_eq!(me.rig.document().text(), last);
        assert!(me.rig.is_unsaved());
    }
    me.ask_to_quit();
    me.answer(question::UNSAVED_TITLE, question::DISCARD);
    assert!(me.rig.app().is_running, "it asks once more");
    me.answer_quit(QUIT_ACTION);
    assert!(!me.rig.app().is_running);
    assert_eq!(me.on_disk(), mine, "the changes were discarded");
    assert_eq!(runs(&me).len(), 1, "nothing else has started a run");
}

#[test]
fn a_person_works_with_a_workflow_by_mouse() {
    work_with_a_workflow(true);
}

#[test]
fn a_person_works_with_a_workflow_by_keyboard() {
    work_with_a_workflow(false);
}

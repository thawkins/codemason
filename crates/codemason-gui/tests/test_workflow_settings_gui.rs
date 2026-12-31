//! The settings of the workflow editor
//! (`codemason_gui::panels::workflow_editor::settings`): that every field
//! reaches the file, what a field says that cannot be stored, and that all of it
//! can be used without a mouse, and without a keyboard where that is promised.
//!
//! Every test runs the whole window of `test_workflow_editor_gui`.

use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::workflow_editor::{Field, Named, Owner, Selection, StepKind, Unfinished};
use codemason_app_core::workflow_pane::{Exit, Link};
use codemason_gui::panels::workflow_editor::settings::{
    ADD_INPUT, ADD_LINK, ADD_ROLE, AGENT_STARTS, ATTEMPTS, COMMAND, COST, DELETE_STEP, DESCRIPTION,
    LINK_EXIT, LINK_TARGET, MESSAGE, MINUTES, PARALLEL, PROMPT, REMOVE_LINK, REPEAT, REPEAT_FROM,
    ROLE, TIMEOUT, USE_FILE_NAME,
};
use codemason_gui::panels::workflow_editor::{REDO, RUN, SAVE, SETTINGS_LABEL, STEPS_LABEL, UNDO};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{CTRL, Rig, open_with};

/// A step of every type, two roles and an input.
fn every_type() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "inputs": { "goal": { "required": true } },
        "roles": {
            "coder": { "agent": "general" },
            "tester": { "agent": "general" },
        },
        "steps": {
            "accept": { "type": "approval", "message": "Fine?" },
            "build": { "type": "command", "run": "true" },
            "make": { "type": "agent", "role": "coder", "prompt": "Do {{inputs.goal}}" },
            "review": { "type": "check", "role": "tester", "prompt": "Is it good?" },
        },
        "links": [
            { "from": "make", "on": "done", "to": "build" },
            { "from": "build", "on": "done", "to": "review" },
            { "from": "review", "on": "confirmed", "to": "accept" },
        ],
    })
}

impl Rig {
    /// What the text of the document holds at `pointer`.
    pub(crate) fn stored(&self, pointer: &str) -> Value {
        let text: Value = serde_json::from_str(self.document().text()).expect("JSON");
        text.pointer(pointer).cloned().unwrap_or(Value::Null)
    }

    /// Selects something, as a press on it would.
    pub(crate) fn select(&mut self, selection: Selection) {
        self.app_mut().change_workflow(|document| {
            document.select(selection);
            Ok(())
        });
        self.harness.run_steps(3);
    }

    pub(crate) fn select_step(&mut self, id: &str) {
        self.select(Selection::Step(id.to_string()));
    }

    /// Gives a control the focus. Tab gets there too, but past the cards of the
    /// graph, which it selects.
    pub(crate) fn go_to(&mut self, role: Role, label: &str) {
        self.harness.get_by_role_and_label(role, label).focus();
        self.harness.run_steps(3);
        assert!(self.is_on(label), "{label}");
    }

    /// Gives the field with this label the focus, and types `text` in the place
    /// of what it holds.
    pub(crate) fn fill(&mut self, label: &str, text: &str) {
        let role = [Role::TextInput, Role::MultilineTextInput]
            .into_iter()
            .find(|role| {
                let mut fields = self.harness.query_all_by_role_and_label(*role, label);
                fields.next().is_some()
            });
        self.go_to(role.unwrap_or_else(|| panic!("no field {label}")), label);
        self.press_with(CTRL, Key::A);
        if text.is_empty() {
            self.press(Key::Delete);
        } else {
            self.type_text(text);
        }
    }

    /// The text in the field with this label.
    pub(crate) fn text_in(&self, label: &str) -> String {
        let field = self.harness.get_by_label(label);
        field.accesskit_node().value().unwrap_or_default()
    }

    /// What the drop-down with this label shows.
    pub(crate) fn chosen(&self, label: &str) -> String {
        let field = self.harness.get_by_role_and_label(Role::ComboBox, label);
        field.accesskit_node().value().unwrap_or_default()
    }

    /// The options of the open menu, and which one has the focus.
    pub(crate) fn menu(&self) -> (Vec<String>, Option<usize>) {
        let items: Vec<_> = self.harness.query_all_by_role(Role::MenuItem).collect();
        let at = items.iter().position(|item| item.is_focused());
        let label = |item: &egui_kittest::Node<'_>| item.accesskit_node().label();
        (items.iter().filter_map(label).collect(), at)
    }

    /// Chooses an option of a drop-down by keyboard.
    pub(crate) fn choose(&mut self, label: &str, option: &str) {
        self.go_to(Role::ComboBox, label);
        self.press(Key::Enter);
        let (options, at) = self.menu();
        let at = at.expect("an option has the focus");
        let to = options.iter().position(|it| it == option);
        let to = to.unwrap_or_else(|| panic!("no {option} in {options:?}"));
        let key = if to < at {
            Key::ArrowUp
        } else {
            Key::ArrowDown
        };
        for _ in 0..to.abs_diff(at) {
            self.press(key);
        }
        self.press(Key::Enter);
        assert_eq!(self.chosen(label), option);
    }

    /// Presses a control by keyboard.
    pub(crate) fn press_on(&mut self, role: Role, label: &str) {
        self.go_to(role, label);
        self.press(Key::Space);
    }

    /// Whether some text on screen contains `part`.
    pub(crate) fn says(&self, part: &str) -> bool {
        let mut nodes = self.harness.query_all_by_label_contains(part);
        nodes.next().is_some()
    }

    fn unfinished(&self) -> Option<(String, String)> {
        let (field, what) = self.document().unfinished()?;
        Some((field.name.clone(), what.text.clone()))
    }

    pub(crate) fn undo(&mut self) {
        self.press_with(CTRL, Key::Z);
    }

    /// The label of the control that has the focus.
    fn focused(&self) -> String {
        let mut nodes = self.harness.query_all_by(|node| node.is_focused());
        let node = nodes.next().expect("something has the focus");
        node.accesskit_node().label().unwrap_or_default()
    }

    /// The card of a step in the graph.
    fn card_of_step(&self, id: &str) -> egui::Rect {
        let cards = self.harness.query_all_by_role(Role::Button);
        let is_of = |label: String| label.starts_with(&format!("{id}, "));
        let mut cards = cards.filter(|card| card.accesskit_node().label().is_some_and(is_of));
        cards.next().expect("a card").rect()
    }

    /// Presses a control with the mouse, after bringing it into view.
    fn mouse_on(&mut self, role: Role, label: &str) {
        let node = self.harness.get_by_role_and_label(role, label);
        node.scroll_to_me();
        self.harness.run_steps(30);
        let at = self.node_rect(role, label).center();
        self.press_at(at);
    }

    /// Whether the field or the control with this label has the focus.
    fn is_on(&self, label: &str) -> bool {
        let mut nodes = self.harness.query_all_by_label(label);
        nodes.any(|node| node.is_focused())
    }
}

// ------------------------------------------------------------------- the fields

#[test]
fn every_field_of_every_step_type_is_stored() {
    let mut rig = open_with(&every_type());

    rig.select_step("make");
    rig.choose(ROLE, "tester");
    rig.fill(PROMPT, "Write it");
    rig.press(Key::Enter);
    rig.type_text("Then test it");
    rig.fill(TIMEOUT, "90");
    let made = json!({
        "type": "agent", "role": "tester", "prompt": "Write it\nThen test it", "timeout_secs": 90,
    });
    assert_eq!(rig.stored("/steps/make"), made);

    rig.select_step("build");
    rig.fill(COMMAND, "cargo test");
    rig.fill(TIMEOUT, "600");
    let made = json!({ "type": "command", "run": "cargo test", "timeout_secs": 600 });
    assert_eq!(rig.stored("/steps/build"), made);

    rig.select_step("accept");
    rig.fill(MESSAGE, "Release it?");
    let made = json!({ "type": "approval", "message": "Release it?" });
    assert_eq!(rig.stored("/steps/accept"), made);

    rig.select_step("review");
    rig.choose(ROLE, "coder");
    rig.fill(PROMPT, "Look at it");
    rig.fill(TIMEOUT, "30");
    rig.press_on(Role::CheckBox, REPEAT);
    // The step that leads here, not the first one.
    let repeat = json!({ "from": "build", "max_attempts": 3 });
    assert_eq!(rig.stored("/steps/review/repeat"), repeat);
    rig.choose(REPEAT_FROM, "make");
    rig.fill(ATTEMPTS, "10");
    let made = json!({
        "type": "check", "role": "coder", "prompt": "Look at it", "timeout_secs": 30,
        "repeat": { "from": "make", "max_attempts": 10 },
    });
    assert_eq!(rig.stored("/steps/review"), made);
    rig.press_on(Role::RadioButton, "Command");
    rig.fill(COMMAND, "make check");
    let made = json!({
        "type": "check", "run": "make check", "timeout_secs": 30,
        "repeat": { "from": "make", "max_attempts": 10 },
    });
    assert_eq!(rig.stored("/steps/review"), made);

    rig.select(Selection::Workflow);
    rig.fill(DESCRIPTION, "Builds it");
    rig.fill(AGENT_STARTS, "7");
    rig.fill(MINUTES, "8");
    rig.fill(PARALLEL, "9");
    rig.press_on(Role::CheckBox, "Input goal is required");
    rig.fill("Default of input goal", "a game");
    rig.fill("Model of role coder", "some/model");
    assert_eq!(rig.stored("/description"), "Builds it");
    let limits = json!({ "agent_starts": 7, "minutes": 8, "parallel": 9 });
    assert_eq!(rig.stored("/limits"), limits);
    assert_eq!(rig.stored("/inputs/goal/default"), "a game");
    assert!(!rig.document().workflow().inputs["goal"].required);
    let coder = json!({ "agent": "general", "model": "some/model" });
    assert_eq!(rig.stored("/roles/coder"), coder);
    let agent = rig.document().agents().iter().find(|it| *it != "general");
    let agent = agent.expect("another agent").clone();
    rig.choose("Agent of role coder", &agent);
    assert_eq!(rig.stored("/roles/coder/agent"), agent.as_str());
}

#[test]
fn typing_in_one_field_is_one_undo_step() {
    let mut rig = open_with(&every_type());
    let before = rig.document().text().to_string();
    rig.select_step("build");
    rig.fill(COMMAND, "a");
    rig.type_text("b");
    rig.type_text("c");
    assert_eq!(rig.stored("/steps/build/run"), "abc");
    assert!(rig.is_on(COMMAND), "the field keeps the focus");
    rig.undo();
    assert_eq!(rig.document().text(), before);
    assert_eq!(rig.text_in(COMMAND), "true");
}

#[test]
fn clearing_an_optional_field_removes_it() {
    let mut flow = every_type();
    flow["steps"]["build"]["timeout_secs"] = json!(60);
    flow["inputs"]["goal"]["default"] = json!("x");
    flow["roles"]["coder"]["model"] = json!("a/b");
    let mut rig = open_with(&flow);
    rig.select_step("build");
    assert_eq!(rig.text_in(TIMEOUT), "60");
    rig.fill(TIMEOUT, "");
    rig.select(Selection::Workflow);
    rig.fill("Default of input goal", "");
    rig.fill("Model of role coder", "");
    for gone in [
        "/steps/build/timeout_secs",
        "/inputs/goal/default",
        "/roles/coder/model",
    ] {
        assert_eq!(rig.stored(gone), Value::Null, "{gone}");
    }
    assert_eq!(rig.unfinished(), None);
}

// -------------------------------------------------------------------- the names

#[test]
fn id_is_renamed_on_enter_or_leaving_and_a_bad_one_says_why() {
    let mut rig = open_with(&every_type());
    let text = rig.document().text().to_string();
    rig.select_step("make");
    rig.fill("Id", "write");
    assert_eq!(rig.document().text(), text, "not at every press");
    rig.press(Key::Enter);
    assert_eq!(rig.steps(), ["accept", "build", "review", "write"]);
    assert_eq!(rig.stored("/links/0/from"), "write");
    assert!(rig.is_on("Id"), "Enter does not leave the field");
    assert_eq!(rig.selected(), &Selection::Step("write".to_string()));

    // Tab uses it too, and goes on to the next control.
    rig.fill("Id", "code");
    rig.press(Key::Tab);
    assert_eq!(rig.steps(), ["accept", "build", "code", "review"]);
    assert!(rig.is_on(ROLE));

    // As does a press elsewhere, which also does what it is for.
    rig.fill("Id", "draft");
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    assert_eq!(rig.steps(), ["accept", "build", "draft", "review"]);
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));

    for (typed, why) in [
        ("Not good", "must be lowercase letters, digits, - or _"),
        ("draft", "`draft` is already used"),
        ("", "it cannot be empty"),
    ] {
        rig.fill("Id", typed);
        rig.press(Key::Enter);
        assert!(rig.says(why), "{why}");
        assert_eq!(rig.text_in("Id"), typed);
        assert!(rig.is_on("Id"));
        assert!(rig.is_disabled(SAVE));
        assert_eq!(rig.steps(), ["accept", "build", "draft", "review"]);
    }
    rig.fill("Id", "build");
    assert!(!rig.is_disabled(SAVE), "the old name is no change");
    rig.undo();
    assert_eq!(rig.steps(), ["accept", "build", "code", "review"]);
}

/// Types `name` in the field `label` of `selection`, and then presses a control
/// with the mouse.
fn press_after_typing(
    (selection, label, name): (&Selection, &str, &str),
    (role, control): (Role, &str),
) -> Rig {
    let mut rig = open_with(&every_type());
    rig.select(selection.clone());
    rig.fill(label, name);
    rig.mouse_on(role, control);
    rig
}

/// Every kind of press on the thing whose name is typed: it does its work under
/// the new name, and when that is refused under the old one.
fn a_press_counts(
    named: (&Selection, &str, &str),
    control: (Role, &str),
    // Where the change is, with `{}` for the name, and the value.
    changed: (&str, &Value),
) {
    let (selection, label, name) = named;
    let old = match selection {
        Selection::Step(id) => id.as_str(),
        Selection::Workflow | Selection::Link(_) => label.rsplit(' ').next().expect("a name"),
    };
    let (place, value) = changed;
    let rig = press_after_typing(named, control);
    let stored = rig.stored(&place.replace("{}", name));
    assert_eq!(&stored, value, "{control:?} after {name}");
    assert_eq!(rig.stored(&place.replace("{}", old)), Value::Null);
    assert_eq!(rig.document().typed_name(), None);
    drop(rig);

    let rig = press_after_typing((selection, label, "Not good"), control);
    let stored = rig.stored(&place.replace("{}", old));
    assert_eq!(&stored, value, "{control:?} after a refused name");
    assert!(rig.says("must be lowercase letters, digits, - or _"));
    assert_eq!(rig.text_in(label), "Not good");
}

#[test]
fn a_press_on_repeat_counts_while_the_id_is_typed() {
    let review = Selection::Step("review".to_string());
    let value = json!({ "from": "build", "max_attempts": 3 });
    let place = ("/steps/{}/repeat", &value);
    a_press_counts((&review, "Id", "judge"), (Role::CheckBox, REPEAT), place);
}

#[test]
fn a_press_on_check_by_counts_while_the_id_is_typed() {
    let review = Selection::Step("review".to_string());
    let value = json!({ "type": "check", "run": "" });
    let control = (Role::RadioButton, "Command");
    a_press_counts((&review, "Id", "judge"), control, ("/steps/{}", &value));
}

#[test]
fn a_press_on_required_counts_while_the_input_is_named() {
    let named = (&Selection::Workflow, "Name of input goal", "aim");
    let control = (Role::CheckBox, "Input goal is required");
    // Not required is the default, which is not written.
    let mut rig = press_after_typing(named, control);
    assert_eq!(rig.stored("/inputs/goal"), Value::Null);
    assert!(!rig.document().workflow().inputs["aim"].required);
    rig.undo();
    rig.undo();
    assert!(rig.document().workflow().inputs["goal"].required);
    drop(rig);
    let refused = (named.0, named.1, "Not good");
    let rig = press_after_typing(refused, control);
    assert!(!rig.document().workflow().inputs["goal"].required);
    assert!(rig.says("must be lowercase letters, digits, - or _"));
}

#[test]
fn a_press_on_the_agent_of_a_role_counts_while_the_role_is_named() {
    let named = (&Selection::Workflow, "Name of role coder", "writer");
    let control = (Role::ComboBox, "Agent of role coder");
    let mut rig = press_after_typing(named, control);
    assert_eq!(rig.stored("/steps/make/role"), "writer");
    let (options, _) = rig.menu();
    let to = options.iter().find(|it| *it != "general");
    let to = to.expect("the menu is open").clone();
    rig.mouse_on(Role::MenuItem, &to);
    assert_eq!(rig.stored("/roles/writer/agent"), to.as_str());
}

#[test]
fn a_press_on_remove_counts_while_the_role_is_named() {
    for name in ["writer", "Not good"] {
        let named = (&Selection::Workflow, "Name of role coder", name);
        let control = (Role::Button, "Remove role coder");
        let rig = press_after_typing(named, control);
        let roles: Vec<_> = rig.document().workflow().roles.keys().collect();
        assert_eq!(roles, ["tester"]);
        assert!(rig.document().can_save().is_ok());
        drop(rig);
    }
}

#[test]
fn a_press_on_add_link_counts_while_the_id_is_typed() {
    let make = Selection::Step("make".to_string());
    for (name, id) in [("write", "write"), ("Not good", "make")] {
        let rig = press_after_typing((&make, "Id", name), (Role::Button, ADD_LINK));
        let links = &rig.document().workflow().links;
        assert_eq!(links.len(), 4, "{name}");
        assert_eq!(links[3].from, id);
        assert_eq!(rig.app().workflow_editor.refused, None);
        assert_eq!(rig.selected(), &Selection::Step(id.to_string()));
        drop(rig);
    }
}

#[test]
fn a_press_on_a_card_counts_while_the_id_is_typed() {
    let make = Selection::Step("make".to_string());
    for (name, card, selected) in [
        ("write", "make", "write"),
        ("write", "build", "build"),
        ("Not good", "make", "make"),
        ("Not good", "build", "build"),
    ] {
        let mut rig = open_with(&every_type());
        rig.select(make.clone());
        rig.fill("Id", name);
        let card = rig.card_of_step(card);
        rig.press_at(card.center());
        let step = Selection::Step(selected.to_string());
        assert_eq!(rig.selected(), &step, "{name}");
        let id = if name == "write" { "write" } else { "make" };
        assert!(rig.steps().contains(&id), "{name}");
        // The keys go on with the selected step.
        rig.type_text("x");
        assert_eq!(rig.app().session.input, "", "{name}");
        rig.press(Key::Delete);
        assert!(!rig.steps().contains(&selected), "{name}");
        drop(rig);
    }
}

#[test]
fn why_a_press_was_refused_stays_when_the_name_is_used() {
    let mut rig = open_with(&every_type());
    rig.select_step("make");
    rig.fill("Id", "write");
    // This link exists.
    let from = rig.node_rect(Role::Button, "done, exit").center();
    let to = rig.card_of_step("build").center();
    rig.drag(from, to);
    rig.harness.drop_at(to);
    rig.harness.run_steps(3);
    assert!(rig.steps().contains(&"write"));
    assert_eq!(rig.document().workflow().links.len(), 3);
    let why = rig.app().workflow_editor.refused.clone();
    assert!(why.expect("a reason").contains("link"));
}

#[test]
fn a_new_input_leaves_the_typed_name_free() {
    let named = (&Selection::Workflow, "Name of input goal", "input-1");
    let rig = press_after_typing(named, (Role::Button, ADD_INPUT));
    let inputs: Vec<_> = rig.document().workflow().inputs.keys().collect();
    assert_eq!(inputs, ["input-1", "input-2"]);
    assert!(rig.is_on("Name of input input-2"));
}

#[test]
fn a_save_that_waits_leaves_what_is_typed() {
    let mut rig = open_with(&every_type());
    rig.select_step("build");
    rig.fill(COMMAND, "false");
    rig.select_step("make");
    rig.fill("Id", "wr");
    // As two presses of Ctrl+S, while the first save runs.
    rig.act(|app| {
        app.save_workflow();
        app.save_workflow();
        app.change_workflow(|document| {
            document.type_name(Named::Step("wr".to_string()), "wri".to_string());
            Ok(())
        });
    });
    rig.settle();
    assert!(rig.steps().contains(&"wr"));
    assert_eq!(rig.text_in("Id"), "wri");
    assert!(rig.is_on("Id"));
    assert!(rig.is_unsaved());
    rig.press(Key::End);
    rig.press(Key::Backspace);
    assert_eq!(rig.steps().len(), 4, "no step is deleted");
    rig.type_text("ite");
    rig.press(Key::Enter);
    assert!(rig.steps().contains(&"write"));
}

#[test]
fn undo_and_redo_of_a_rename_stay_in_the_field() {
    let mut rig = open_with(&every_type());
    rig.select_step("make");
    rig.fill("Id", "write");
    rig.press(Key::Enter);
    for _ in 0..2 {
        rig.undo();
        assert_eq!(rig.selected(), &Selection::Step("make".to_string()));
        assert_eq!(rig.text_in("Id"), "make");
        assert!(rig.is_on("Id"));
        rig.press_with(CTRL | egui::Modifiers::SHIFT, Key::Z);
        assert_eq!(rig.selected(), &Selection::Step("write".to_string()));
        assert_eq!(rig.text_in("Id"), "write");
        assert!(rig.is_on("Id"));
    }
    rig.select(Selection::Workflow);
    rig.fill("Name of role coder", "writer");
    rig.press(Key::Enter);
    rig.undo();
    assert!(rig.is_on("Name of role coder"));
}

#[test]
fn redo_waits_until_a_typed_name_is_used() {
    let mut rig = open_with(&every_type());
    rig.select_step("build");
    rig.fill(COMMAND, "false");
    rig.undo();
    assert!(!rig.is_disabled(REDO));
    rig.fill("Id", "comp");
    assert!(rig.is_disabled(REDO));
    rig.press_with(CTRL | egui::Modifiers::SHIFT, Key::Z);
    assert_eq!(rig.text_in("Id"), "comp", "what was typed is not lost");
    rig.fill("Id", "build");
    assert!(!rig.is_disabled(REDO));
}

#[test]
fn undo_takes_back_only_the_name_in_its_field() {
    for (typed, refused) in [("comp", false), ("Not good", true)] {
        for by_mouse in [false, true] {
            let what = format!("{typed}, by mouse: {by_mouse}");
            let mut rig = open_with(&every_type());
            rig.select_step("build");
            rig.fill(COMMAND, "false");
            rig.fill("Id", typed);
            if refused {
                rig.press(Key::Enter);
                assert!(rig.is_disabled(SAVE), "{what}");
            }
            let undo = |rig: &mut Rig| {
                if by_mouse {
                    rig.mouse_on(Role::Button, UNDO);
                } else {
                    rig.undo();
                }
            };
            undo(&mut rig);
            assert_eq!(rig.text_in("Id"), "build", "{what}");
            assert_eq!(rig.text_in(COMMAND), "false", "{what}");
            undo(&mut rig);
            assert_eq!(rig.text_in(COMMAND), "true", "{what}");
            assert_eq!(rig.steps().len(), 4);
        }
    }
}

#[test]
fn a_rename_that_saving_refuses_is_explained_until_it_is_repaired() {
    let mut rig = open_listed_twice();
    let why = "The file lists the position of `make` twice. `Arrange` repairs it.";
    rig.select_step("make");
    rig.fill("Id", "write");
    rig.press_with(CTRL, Key::S);
    rig.settle();
    assert!(rig.is_shown(why));
    rig.click("Arrange");
    assert!(!rig.is_shown(why));
}

/// A typed name outlives a question, however the question was opened.
#[test]
fn a_typed_name_is_not_lost_with_a_question() {
    for (what, mouse) in [("Close", true), ("by itself", false)] {
        let mut rig = open_with(&every_type());
        rig.select(Selection::Workflow);
        rig.fill("Name of role coder", "writer");
        if mouse {
            rig.mouse_on(Role::Button, "Close");
        } else {
            rig.act(|app| app.close_workflow_editor());
            rig.harness.run_steps(3);
        }
        assert!(rig.app().workflow_editor.question.is_some(), "{what}");
        rig.act(|app| app.answer_workflow_question(Answer::Cancel));
        rig.harness.run_steps(3);
        let roles: Vec<_> = rig.document().workflow().roles.keys().collect();
        assert_eq!(roles, ["tester", "writer"], "{what}");
    }
}

/// A screen reader can move the focus in the frame in which something is typed.
#[test]
fn typing_another_name_at_once_does_not_lose_the_first() {
    for (typed, is_good) in [("writer", true), ("Not good", false)] {
        let mut rig = open_with(&every_type());
        rig.select(Selection::Workflow);
        rig.fill("Name of role coder", typed);
        rig.harness.get_by_label("Name of role tester").focus();
        let input = rig.harness.input_mut();
        input.events.push(egui::Event::Text("s".to_string()));
        rig.harness.run_steps(3);
        let roles: Vec<_> = rig.document().workflow().roles.keys().collect();
        assert_eq!(roles.len(), 2);
        assert!(!roles.contains(&&"tester".to_string()), "typed: {roles:?}");
        if is_good {
            assert!(roles.contains(&&"writer".to_string()), "{roles:?}");
        } else {
            assert_eq!(rig.text_in("Name of role coder"), typed);
            assert!(rig.says("must be lowercase letters, digits, - or _"));
        }
    }
}

#[test]
fn saving_from_the_id_field_uses_the_id() {
    let mut rig = open_with(&every_type());
    rig.select_step("make");
    rig.fill("Id", "write");
    rig.press_with(CTRL, Key::S);
    rig.settle();
    let saved = std::fs::read_to_string(rig.path("flow")).expect("saved");
    assert!(saved.contains("\"write\""), "{saved}");
    assert!(!rig.is_unsaved());
    assert!(rig.is_on("Id"), "typing can go on");
}

#[test]
fn roles_and_inputs_are_renamed_with_their_references() {
    let mut rig = open_with(&every_type());
    rig.fill("Name of role coder", "writer");
    rig.press(Key::Tab);
    assert_eq!(rig.stored("/steps/make/role"), "writer");
    assert!(rig.is_on("Agent of role writer"), "the focus goes on");
    rig.fill("Name of input goal", "aim");
    rig.press(Key::Enter);
    assert_eq!(rig.stored("/steps/make/prompt"), "Do {{inputs.aim}}");
    assert!(rig.is_on("Name of input aim"));

    rig.fill("Name of role writer", "tester");
    rig.press(Key::Enter);
    assert!(rig.says("`tester` is already used"));
    assert_eq!(rig.stored("/steps/make/role"), "writer");
    rig.undo();
    assert_eq!(rig.text_in("Name of role writer"), "writer");
    assert_eq!(rig.stored("/steps/make/prompt"), "Do {{inputs.aim}}");
    rig.undo();
    assert_eq!(rig.stored("/steps/make/prompt"), "Do {{inputs.goal}}");
}

#[test]
fn inputs_and_roles_are_added_and_removed() {
    let mut rig = open_with(&every_type());
    rig.press_on(Role::Button, ADD_INPUT);
    assert!(
        rig.is_on("Name of input input-1"),
        "it can be named at once"
    );
    rig.press_with(CTRL, Key::A);
    rig.type_text("size");
    rig.press(Key::Enter);
    assert_eq!(rig.stored("/inputs/size"), json!({ "required": true }));
    rig.press_on(Role::Button, ADD_ROLE);
    assert!(rig.is_on("Name of role role-1"));
    assert_eq!(rig.stored("/roles/role-1/agent"), "general");
    rig.press_on(Role::Button, "Remove role role-1");
    rig.press_on(Role::Button, "Remove input size");
    assert_eq!(rig.stored("/roles/role-1"), Value::Null);
    assert_eq!(rig.stored("/inputs/size"), Value::Null);
    let before = rig.app().session.input.clone();
    rig.type_text("x");
    assert_eq!(rig.app().session.input, before, "the tab has the keyboard");
}

// ------------------------------------------------------------------- unfinished

#[test]
fn bad_number_stays_in_the_field_and_blocks_save() {
    let mut rig = open_with(&every_type());
    rig.select_step("build");
    for bad in ["12x", "0", "-1", "1.5", "+3", "99999999999999999999999"] {
        rig.fill(TIMEOUT, bad);
        assert_eq!(rig.text_in(TIMEOUT), bad);
        assert!(rig.says("use a whole number that is 1 or more"), "{bad}");
        assert!(rig.is_disabled(SAVE) && rig.is_disabled(RUN));
        assert!(
            rig.says("Step `build`: finish `Timeout in seconds` first"),
            "{bad}"
        );
        assert_eq!(rig.stored("/steps/build/timeout_secs"), Value::Null);
    }
    rig.fill(TIMEOUT, "12");
    assert_eq!(rig.stored("/steps/build/timeout_secs"), 12);
    assert!(!rig.is_disabled(SAVE));

    rig.select_step("review");
    rig.press_on(Role::CheckBox, REPEAT);
    for bad in ["1", "11", ""] {
        rig.fill(ATTEMPTS, bad);
        assert!(rig.says("use a whole number from 2 to 10"), "{bad}");
        assert_eq!(rig.stored("/steps/review/repeat/max_attempts"), 3);
    }
    rig.fill(ATTEMPTS, "2");
    rig.select(Selection::Workflow);
    for label in [AGENT_STARTS, MINUTES, PARALLEL] {
        for bad in ["", "0", "4294967296"] {
            rig.fill(label, bad);
            assert_eq!(rig.unfinished(), Some((label.to_string(), bad.to_string())));
        }
        rig.fill(label, "5");
    }
    assert_eq!(rig.unfinished(), None);
}

#[test]
fn selecting_another_step_keeps_the_unfinished_warning() {
    let mut rig = open_with(&every_type());
    rig.select_step("build");
    rig.fill(TIMEOUT, "12x");
    rig.select_step("make");
    assert_eq!(
        rig.text_in(TIMEOUT),
        "",
        "that is the field of another step"
    );
    assert!(rig.says("Step `build`: finish `Timeout in seconds` first"));
    assert!(rig.is_disabled(SAVE));
    rig.select_step("build");
    assert_eq!(rig.text_in(TIMEOUT), "12x");
}

#[test]
fn a_field_that_goes_no_longer_blocks_save() {
    let mut rig = open_with(&every_type());
    let is_free = |rig: &Rig| rig.unfinished().is_none() && !rig.is_disabled(SAVE);
    rig.select_step("review");
    rig.press_on(Role::CheckBox, REPEAT);
    rig.fill(ATTEMPTS, "many");
    assert!(!is_free(&rig));
    rig.press_on(Role::CheckBox, REPEAT);
    assert!(is_free(&rig), "repeat is off");

    // The other form of a check has other fields.
    for (label, form) in [(PROMPT, "Command"), (COMMAND, "Agent")] {
        let field = Field {
            owner: Owner::Step("review".to_string()),
            name: label.to_string(),
        };
        let what = Unfinished {
            text: "x".to_string(),
            why: "y".to_string(),
        };
        let document = rig.app_mut().workflow_editor.document.as_mut();
        document
            .expect("open")
            .set_unfinished(&field, Some(what.clone()));
        rig.press_on(Role::RadioButton, form);
        assert!(is_free(&rig), "{form}");
    }

    rig.select(Selection::Workflow);
    for (name, remove) in [
        ("Name of role coder", "Remove role coder"),
        ("Name of input goal", "Remove input goal"),
    ] {
        rig.fill(name, "No good");
        rig.press(Key::Enter);
        assert!(!is_free(&rig));
        rig.press_on(Role::Button, remove);
        assert_eq!(rig.unfinished(), None, "{remove}");
    }
    rig.fill("Name of role tester", "No good");
    rig.press(Key::Enter);
    rig.fill("Name of role tester", "critic");
    rig.press(Key::Enter);
    assert_eq!(rig.unfinished(), None, "renamed");
}

#[test]
fn check_form_switch_is_undone_in_one_step() {
    let mut rig = open_with(&every_type());
    let text = rig.document().text().to_string();
    rig.select_step("review");
    rig.press_on(Role::RadioButton, "Command");
    assert_eq!(
        rig.stored("/steps/review"),
        json!({ "type": "check", "run": "" })
    );
    rig.undo();
    assert_eq!(rig.document().text(), text);
    assert_eq!(rig.text_in(PROMPT), "Is it good?");
}

#[test]
fn a_check_with_both_forms_is_put_right_by_either_choice() {
    let mut flow = every_type();
    flow["steps"]["review"]["run"] = json!("true");
    let mut rig = open_with(&flow);
    rig.select_step("review");
    rig.press_on(Role::RadioButton, "Agent");
    assert_eq!(rig.stored("/steps/review"), every_type()["steps"]["review"]);
}

// ------------------------------------------------------------------------ links

#[test]
fn add_and_remove_a_link_by_keyboard() {
    let mut rig = open_with(&every_type());
    rig.select_step("make");
    let links = rig.document().workflow().links.len();
    rig.choose(LINK_EXIT, "failed");
    rig.choose(LINK_TARGET, "review");
    rig.press_on(Role::Button, ADD_LINK);
    let added = Link {
        from: "make".to_string(),
        on: Exit::Failed,
        to: "review".to_string(),
    };
    assert!(rig.document().workflow().links.contains(&added));
    // One that exists is not offered again, nor a link to the step itself.
    rig.go_to(Role::ComboBox, LINK_TARGET);
    rig.press(Key::Enter);
    assert_eq!(rig.menu().0, ["accept", "build"]);
    rig.press(Key::Escape);

    rig.press_on(Role::Button, "Remove link failed -> review");
    assert_eq!(rig.document().workflow().links.len(), links);
    assert!(!rig.document().workflow().links.contains(&added));

    // A link can also be selected from here, and removed then.
    rig.go_to(Role::ListItem, "done -> build");
    rig.press(Key::Enter);
    let link = Link {
        from: "make".to_string(),
        on: Exit::Done,
        to: "build".to_string(),
    };
    assert_eq!(rig.selected(), &Selection::Link(link));
    for fact in ["From: make", "Exit: done", "To: build"] {
        assert!(rig.is_shown(fact), "{fact}");
    }
    rig.press_on(Role::Button, REMOVE_LINK);
    assert_eq!(rig.document().workflow().links.len(), links - 1);
}

#[test]
fn a_link_of_an_unknown_step_can_be_removed() {
    let mut flow = every_type();
    let links = flow["links"].as_array_mut().expect("links");
    links.push(json!({ "from": "gone", "on": "done", "to": "make" }));
    links.push(json!({ "from": "gone", "on": "done", "to": "lost" }));
    let mut rig = open_with(&flow);
    rig.press_on(Role::Button, "Remove link gone done -> lost");
    rig.select_step("make");
    rig.press_on(Role::Button, "Remove link gone done -> make");
    assert_eq!(rig.document().workflow().links.len(), 3);
}

#[test]
fn a_step_and_a_link_are_deleted_with_the_mouse_alone() {
    let mut rig = open_with(&every_type());
    let row = rig.node_rect(Role::ListBoxOption, "make, agent, ready");
    rig.press_at(row.center());
    rig.click_in_view("Remove link done -> build");
    assert_eq!(rig.document().workflow().links.len(), 2);
    rig.click_in_view(DELETE_STEP);
    assert_eq!(rig.steps(), ["accept", "build", "review"]);

    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    rig.harness.get_by_label("done -> review").scroll_to_me();
    rig.harness.run_steps(30);
    let at = rig.node_rect(Role::ListItem, "done -> review").center();
    rig.press_at(at);
    rig.click_in_view(REMOVE_LINK);
    assert_eq!(rig.document().workflow().links.len(), 1);
}

impl Rig {
    /// Clicks a button after turning the wheel until it can be seen.
    fn click_in_view(&mut self, label: &str) {
        let node = self.harness.get_by_role_and_label(Role::Button, label);
        node.scroll_to_me();
        self.harness.run_steps(30);
        self.click(label);
    }
}

/// Text that moves under the pointer while its button is down is selected by that, and
/// the next key overwrites it.
#[test]
fn a_press_on_a_cut_field_moves_nothing() {
    let lines = "first line of it\nsecond line of it\nthird line of it";
    let mut flow = every_type();
    flow["inputs"]["goal"]["default"] = json!("hello world");
    flow["steps"]["make"]["prompt"] = json!(lines);
    let make = Selection::Step("make".to_string());
    for (selection, role, label, pointer, value) in [
        (
            Selection::Workflow,
            Role::TextInput,
            "Default of input goal",
            "/inputs/goal/default",
            "hello world",
        ),
        (
            make,
            Role::MultilineTextInput,
            PROMPT,
            "/steps/make/prompt",
            lines,
        ),
    ] {
        for frames in [5, 0] {
            let when = format!("{label} held for {frames} frames");
            let mut rig = open_with(&flow);
            rig.harness.set_size(egui::vec2(1600.0, 760.0));
            rig.harness.run_steps(20);
            let top = rig.node_rect(Role::ListBox, STEPS_LABEL).top();
            rig.select(selection.clone());
            // Only its last line stays in sight.
            let place = rig.node_rect(role, label);
            let top = rig
                .harness
                .get_by_label(SETTINGS_LABEL)
                .rect()
                .top()
                .min(top);
            let by = place.bottom() - top - 20.0;
            rig.wheel_down_at(egui::pos2(place.center().x, top + 100.0), by);
            let place = rig.node_rect(role, label);
            let at = egui::pos2(place.left() + 50.0, place.bottom() - 8.0);
            rig.hold_mouse(at, frames);
            assert!(rig.is_on(label), "{when}");
            let after = rig.node_rect(role, label);
            rig.type_text("X");
            let typed = rig.stored(pointer);
            let typed = typed.as_str().expect("a text");
            assert!(typed.contains('X'), "{typed:?}, {when}");
            assert_eq!(typed.replacen('X', "", 1), value, "{when}");
            assert_eq!(after, place, "{when}");

            // By keyboard it still comes into view.
            rig.wheel_down_at(egui::pos2(place.center().x, top + 100.0), 60.0);
            rig.press_with(egui::Modifiers::SHIFT, Key::Tab);
            rig.press(Key::Tab);
            rig.harness.run_steps(20);
            assert!(rig.is_on(label), "{when}");
            let shown = rig.node_rect(role, label);
            assert!(shown.top() >= top, "{shown} {top}, {when}");
        }
    }
}

/// The focus comes to its name from a press on another control.
#[test]
fn a_press_on_add_role_brings_the_new_name_into_view() {
    let mut rig = open_with(&every_type());
    rig.harness.set_size(egui::vec2(1600.0, 760.0));
    rig.select(Selection::Workflow);
    let add = rig.harness.get_by_role_and_label(Role::Button, ADD_ROLE);
    add.scroll_to_me();
    rig.harness.run_steps(30);
    let add = rig.node_rect(Role::Button, ADD_ROLE);
    // At the lower edge of the column, so that the new role is below it.
    let bottom = rig.node_rect(Role::ListBox, STEPS_LABEL).bottom();
    rig.wheel_down_at(add.center(), add.bottom() - bottom + 4.0);
    let at = rig.node_rect(Role::Button, ADD_ROLE).center();
    rig.press_at(at);
    rig.harness.run_steps(20);
    let label = rig.focused();
    assert!(label.starts_with("Name of role "), "{label}");
    let name = rig.node_rect(Role::TextInput, &label);
    assert!(name.bottom() <= bottom, "{name} {bottom}");
}

// ----------------------------------------------------------------- the keyboard

#[test]
fn tab_goes_from_the_list_through_all_settings_of_the_selection() {
    let mut flow = every_type();
    flow["name"] = json!("other");
    let mut rig = open_with(&flow);
    let of_a_step = [
        "Id",
        ROLE,
        PROMPT,
        TIMEOUT,
        "done -> build",
        "Remove link done -> build",
        LINK_EXIT,
        LINK_TARGET,
        ADD_LINK,
        DELETE_STEP,
    ];
    let of_the_workflow = [
        DESCRIPTION,
        "Remove input goal",
        "Name of input goal",
        "Input goal is required",
        "Default of input goal",
        ADD_INPUT,
        "Remove role coder",
        "Name of role coder",
        "Agent of role coder",
        "Model of role coder",
        "Remove role tester",
        "Name of role tester",
        "Agent of role tester",
        "Model of role tester",
        ADD_ROLE,
        AGENT_STARTS,
        MINUTES,
        PARALLEL,
        COST,
        USE_FILE_NAME,
    ];
    // Side by side, and stacked.
    for (width, selection, labels) in [
        (1600.0, Selection::Workflow, &of_the_workflow[..]),
        (1600.0, Selection::Step("make".to_string()), &of_a_step[..]),
        (700.0, Selection::Workflow, &of_the_workflow[..]),
        (700.0, Selection::Step("make".to_string()), &of_a_step[..]),
    ] {
        rig.harness.set_size(egui::vec2(width, 1000.0));
        rig.harness.run_steps(5);
        let settings = rig.harness.get_by_label(SETTINGS_LABEL).rect();
        let list = rig.node_rect(Role::ListBox, STEPS_LABEL);
        assert_eq!(settings.left() > list.right(), width > 1000.0);
        rig.select(selection);
        rig.go_to(Role::ListBox, STEPS_LABEL);
        let mut stops = Vec::new();
        for _ in 0..=labels.len() {
            rig.press(Key::Tab);
            stops.push(rig.focused());
        }
        // Then the graph, from its first card on.
        let mut expected = labels.to_vec();
        expected.push("accept, approval, ready");
        assert_eq!(stops, expected, "at {width}");
    }
}

#[test]
fn an_open_menu_keeps_the_keyboard_in_the_tab() {
    let mut rig = open_with(&every_type());
    rig.select_step("make");
    rig.go_to(Role::ComboBox, ROLE);
    rig.press(Key::Enter);
    assert_eq!(rig.menu().1, Some(0));
    for (key, at) in [(Key::ArrowDown, 1), (Key::Tab, 0), (Key::Tab, 1)] {
        rig.type_text("hello");
        rig.press(Key::Backspace);
        rig.press(key);
        assert_eq!(rig.menu().1, Some(at), "{key:?}");
    }
    rig.press(Key::Escape);
    assert_eq!(rig.menu().0, [""; 0], "Escape closes it");
    assert!(rig.is_on(ROLE));
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "", "nothing reaches the chat");
    assert_eq!(rig.steps().len(), 4);
    assert_eq!(rig.stored("/steps/make/role"), "coder");
}

// ---------------------------------------------------------------- what is wrong

#[test]
fn an_agent_that_is_not_known_stays_shown() {
    let mut flow = every_type();
    flow["roles"]["coder"]["agent"] = json!("no-such");
    flow["steps"]["review"]["role"] = json!("nobody");
    let mut rig = open_with(&flow);
    let text = rig.document().text().to_string();
    assert_eq!(rig.chosen("Agent of role coder"), "no-such (not found)");
    rig.select_step("review");
    assert_eq!(rig.chosen(ROLE), "nobody (not found)");
    rig.choose(ROLE, "coder");
    rig.undo();
    assert_eq!(rig.document().text(), text);
}

#[test]
fn use_the_file_name_fixes_the_problem() {
    let mut flow = every_type();
    flow["name"] = json!("other");
    let mut rig = open_with(&flow);
    assert!(rig.is_disabled(RUN));
    rig.press_on(Role::Button, USE_FILE_NAME);
    assert_eq!(rig.stored("/name"), "flow");
    assert!(!rig.is_shown(USE_FILE_NAME));
    assert_eq!(rig.document().issues(), []);
}

#[test]
fn problems_are_shown_whole() {
    let mut flow = every_type();
    let long = "a-role-with-a-very-long-name-that-does-not-fit-on-one-line-of-the-settings";
    flow["steps"]["make"]["role"] = json!(long);
    let mut rig = open_with(&flow);
    rig.select_step("make");
    let issues = rig.document().issues().iter();
    let own: Vec<String> = issues
        .filter(|issue| issue.step.as_deref() == Some("make"))
        .map(|issue| format!("Error: {}", issue.message))
        .collect();
    assert_ne!(own, [""; 0]);
    for problem in own {
        let node = rig.harness.get_by_label(&problem);
        let rect = node.rect();
        assert!(rect.height() > 30.0, "on several lines: {rect:?}");
        assert!(
            rect.width() < 300.0,
            "not wider than the settings: {rect:?}"
        );
    }
}

/// [`every_type`] with two positions for `make`, which no value can hold.
fn open_listed_twice() -> Rig {
    let text = every_type().to_string();
    let twice = r#""layout":{"make":[0,0],"make":[9,9]},"version":1"#;
    let text = text.replace(r#""version":1"#, twice);
    let mut rig = open_with(&every_type());
    rig.write("flow", &text);
    rig.act(|app| app.close_workflow_editor());
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.settle();
    rig
}

#[test]
fn a_step_listed_twice_in_the_layout_is_explained() {
    let mut rig = open_listed_twice();
    rig.select_step("make");
    let why = "The file lists the position of `make` twice. `Arrange` repairs it.";
    rig.fill("Id", "write");
    rig.press(Key::Enter);
    assert!(rig.is_shown(why));
    assert_eq!(rig.text_in("Id"), "make", "the old id is back");
    // Also when the press that ends the typing selects a step.
    for card in ["make", "build"] {
        rig.select_step("make");
        assert!(!rig.is_shown(why));
        rig.fill("Id", "write");
        let at = rig.card_of_step(card).center();
        rig.press_at(at);
        assert_eq!(rig.selected(), &Selection::Step(card.to_string()));
        assert!(rig.is_shown(why), "after a press on {card}");
    }
    rig.select_step("make");
    rig.click("Arrange");
    assert!(!rig.is_shown(why));
    rig.fill("Id", "write");
    rig.press(Key::Enter);
    assert_eq!(rig.steps(), ["accept", "build", "review", "write"]);
}

#[test]
fn settings_text_is_literal() {
    let odd = "**bold** [link](http://x) ![i](file:///x) <b>&amp;</b>";
    let mut flow = every_type();
    flow["description"] = json!(odd);
    flow["steps"]["make"]["prompt"] = json!(odd);
    flow["steps"]["make"]["role"] = json!(odd);
    flow["steps"]["build"]["run"] = json!(odd);
    let mut rig = open_with(&flow);
    assert_eq!(rig.text_in(DESCRIPTION), odd);
    rig.select_step("make");
    assert_eq!(rig.text_in(PROMPT), odd);
    assert_eq!(rig.chosen(ROLE), format!("{odd} (not found)"));
    assert!(rig.says(odd), "in the problem");
    let mut links = rig.harness.query_all_by_role(Role::Link);
    assert!(links.next().is_none());
    drop(links);
    rig.select_step("build");
    assert_eq!(rig.text_in(COMMAND), odd);
}

/// The kinds of control in the settings.
const CONTROLS: [Role; 7] = [
    Role::TextInput,
    Role::MultilineTextInput,
    Role::ComboBox,
    Role::CheckBox,
    Role::RadioButton,
    Role::Button,
    Role::ListItem,
];

impl Rig {
    /// The role and the label of every control in the settings, and whether it
    /// can be used.
    fn controls(&self) -> Vec<(Role, String, bool)> {
        let title = self.harness.get_by_label(SETTINGS_LABEL).rect();
        let is_below = |rect: egui::Rect| {
            let across = title.left()..title.left() + 300.0;
            across.contains(&rect.left()) && rect.top() > title.top()
        };
        let of_role = |role| {
            let nodes = self.harness.query_all_by_role(role);
            let nodes = nodes.filter(move |node| is_below(node.rect()));
            nodes.map(move |node| {
                let node = node.accesskit_node();
                (role, node.label().unwrap_or_default(), !node.is_disabled())
            })
        };
        let of_the_prompt = |label: &str| ["YOLO", "Clear"].contains(&label);
        let all = CONTROLS.into_iter().flat_map(of_role);
        all.filter(|(_, label, _)| !of_the_prompt(label)).collect()
    }
}

#[test]
fn nothing_can_be_changed_in_the_settings_while_a_question_is_open() {
    let mut rig = open_with(&every_type());
    rig.harness.set_size(egui::vec2(1600.0, 1000.0));
    rig.app_mut()
        .change_workflow(|document| document.add_step(StepKind::Command));
    let link = rig.document().workflow().links[0].clone();
    let mut kinds = Vec::new();
    for selection in [
        Selection::Workflow,
        Selection::Step("make".to_string()),
        Selection::Step("review".to_string()),
        Selection::Link(link),
    ] {
        rig.select(selection.clone());
        let before = rig.controls();
        kinds.extend(before.iter().filter(|it| it.2).map(|it| it.0));
        rig.act(|app| app.close_workflow_editor());
        rig.harness.run_steps(3);
        let during = rig.controls();
        assert_eq!(during.len(), before.len(), "{selection:?}");
        let usable: Vec<_> = during.iter().filter(|it| it.2).collect();
        assert!(usable.is_empty(), "{selection:?}: {usable:?}");
        rig.act(|app| app.answer_workflow_question(Answer::Cancel));
        rig.harness.run_steps(3);
        assert_eq!(rig.controls(), before, "{selection:?}");
    }
    for role in CONTROLS {
        assert!(kinds.contains(&role), "{role:?} was checked");
    }
}

/// Two files can have a step of the same name. A field of the one says nothing
/// about the other, such as where its caret is.
#[test]
fn a_field_of_another_file_is_another_one() {
    let mut flow = every_type();
    let mut rig = open_with(&flow);
    flow["name"] = json!("other");
    rig.write("other", &flow.to_string());
    let type_in_id = |rig: &mut Rig| {
        rig.select_step("build");
        rig.go_to(Role::TextInput, "Id");
        rig.type_text("x");
        rig.text_in("Id")
    };
    assert_eq!(type_in_id(&mut rig), "buildx");
    rig.undo();
    rig.press(Key::Home);

    // The field is the same one after another step was shown.
    rig.select_step("make");
    assert_eq!(type_in_id(&mut rig), "xbuild");
    rig.undo();
    assert!(!rig.is_unsaved());

    rig.act(|app| app.edit_workflow("other".to_string()));
    rig.settle();
    assert_eq!(rig.document().file().name, "other");
    assert_eq!(type_in_id(&mut rig), "buildx");
}

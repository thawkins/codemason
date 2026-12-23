//! The settings of the workflow editor
//! (`codemason_gui::panels::workflow_editor::settings`): that every field
//! reaches the file, what a field says that cannot be stored, and that all of it
//! can be used without a mouse, and without a keyboard where that is promised.
//!
//! Every test runs the whole window of `test_workflow_editor_gui`.

use codemason_app_core::workflow_editor::{Field, Owner, Selection, StepKind, Unfinished};
use codemason_app_core::workflow_pane::{Exit, Link};
use codemason_gui::panels::workflow_editor::settings::{
    ADD_INPUT, ADD_LINK, ADD_ROLE, AGENT_STARTS, ATTEMPTS, COMMAND, DELETE_STEP, DESCRIPTION,
    LINK_EXIT, LINK_TARGET, MESSAGE, MINUTES, PARALLEL, PROMPT, REMOVE_LINK, REPEAT, REPEAT_FROM,
    ROLE, TIMEOUT, USE_FILE_NAME,
};
use codemason_gui::panels::workflow_editor::{RUN, SAVE, SETTINGS_LABEL, STEPS_LABEL};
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
    fn stored(&self, pointer: &str) -> Value {
        let text: Value = serde_json::from_str(self.document().text()).expect("JSON");
        text.pointer(pointer).cloned().unwrap_or(Value::Null)
    }

    /// Selects something, as a press on it would.
    fn select(&mut self, selection: Selection) {
        self.app_mut().change_workflow(|document| {
            document.select(selection);
            Ok(())
        });
        self.harness.run_steps(3);
    }

    fn select_step(&mut self, id: &str) {
        self.select(Selection::Step(id.to_string()));
    }

    /// Gives a control the focus. Tab gets there too, but past the cards of the
    /// graph, which it selects.
    fn go_to(&mut self, role: Role, label: &str) {
        self.harness.get_by_role_and_label(role, label).focus();
        self.harness.run_steps(3);
        assert!(self.is_on(label), "{label}");
    }

    /// Gives the field with this label the focus, and types `text` in the place
    /// of what it holds.
    fn fill(&mut self, label: &str, text: &str) {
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
    fn text_in(&self, label: &str) -> String {
        let field = self.harness.get_by_label(label);
        field.accesskit_node().value().unwrap_or_default()
    }

    /// What the drop-down with this label shows.
    fn chosen(&self, label: &str) -> String {
        let field = self.harness.get_by_role_and_label(Role::ComboBox, label);
        field.accesskit_node().value().unwrap_or_default()
    }

    /// The options of the open menu, and which one has the focus.
    fn menu(&self) -> (Vec<String>, Option<usize>) {
        let items: Vec<_> = self.harness.query_all_by_role(Role::MenuItem).collect();
        let at = items.iter().position(|item| item.is_focused());
        let label = |item: &egui_kittest::Node<'_>| item.accesskit_node().label();
        (items.iter().filter_map(label).collect(), at)
    }

    /// Chooses an option of a drop-down by keyboard.
    fn choose(&mut self, label: &str, option: &str) {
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
    fn press_on(&mut self, role: Role, label: &str) {
        self.go_to(role, label);
        self.press(Key::Space);
    }

    /// Whether some text on screen contains `part`.
    fn says(&self, part: &str) -> bool {
        let mut nodes = self.harness.query_all_by_label_contains(part);
        nodes.next().is_some()
    }

    fn unfinished(&self) -> Option<(String, String)> {
        let (field, what) = self.document().unfinished()?;
        Some((field.name.clone(), what.text.clone()))
    }

    fn undo(&mut self) {
        self.press_with(CTRL, Key::Z);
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
        "Name of input goal",
        "Input goal is required",
        "Default of input goal",
        ADD_INPUT,
        "Name of role coder",
        "Agent of role coder",
        "Model of role coder",
        ADD_ROLE,
        AGENT_STARTS,
        MINUTES,
        PARALLEL,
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
        let mut left = labels.iter();
        let mut next = left.next();
        for _ in 0..40 {
            rig.press(Key::Tab);
            if next.is_some_and(|label| rig.is_on(label)) {
                next = left.next();
            }
        }
        assert_eq!(next, None, "Tab reaches it in this order at {width}");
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

#[test]
fn a_step_listed_twice_in_the_layout_is_explained() {
    let text = every_type().to_string();
    let twice = r#""layout":{"make":[0,0],"make":[9,9]},"version":1"#;
    let text = text.replace(r#""version":1"#, twice);
    let mut rig = open_with(&every_type());
    rig.write("flow", &text);
    rig.act(|app| app.close_workflow_editor());
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.settle();
    rig.select_step("make");
    let why = "The file lists the position of `make` twice. `Arrange` repairs it.";
    rig.fill("Id", "write");
    rig.press(Key::Enter);
    assert!(rig.is_shown(why));
    assert_eq!(rig.text_in("Id"), "make", "the old id is back");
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

#[test]
fn nothing_can_be_changed_in_the_settings_while_a_question_is_open() {
    let mut rig = open_with(&every_type());
    rig.app_mut()
        .change_workflow(|document| document.add_step(StepKind::Command));
    rig.harness.run_steps(3);
    rig.act(|app| app.close_workflow_editor());
    rig.harness.run_steps(3);
    let field = rig.harness.get_by_label(COMMAND);
    assert!(field.accesskit_node().is_disabled());
    assert!(rig.is_disabled(DELETE_STEP));
}

//! The Ask step in the workflow editor: making its form, changing it, and what the
//! start question, the dry run and a proposal say of it.
//!
//! The tests run the whole window of `test_workflow_editor_gui`.

use codemason_app_core::workflow_editor::{MAX_FIELDS, Selection};
use codemason_gui::panels::workflow_editor::proposal::effect_lines;
use codemason_gui::panels::workflow_editor::settings::{
    ADD_FIELD, ADD_LINK, LINK_EXIT, MESSAGE, NO_STARTING_VALUE,
};
use codemason_gui::panels::workflow_editor::{ADD_ASK, DRY_RUN, RUN};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{CTRL, Rig, open_with};

/// `details` asks for a version and a target; `release` and `is-live` read them.
fn flow() -> Value {
    json!({
        "version": 5,
        "name": "flow",
        "roles": { "writer": { "agent": "general" } },
        "steps": {
            "details": {
                "type": "ask", "message": "What do we release?",
                "fields": [
                    { "name": "version", "label": "Version", "type": "text", "required": true },
                    { "name": "target", "type": "choice", "options": ["test", "live"] },
                ],
            },
            "is-live": {
                "type": "condition", "value": "{{steps.details.output}}",
                "field": "target", "compare": "is", "with": "live",
            },
            "release": {
                "type": "agent", "role": "writer",
                "prompt": "Release {{steps.details.answers.version}}",
            },
        },
        "links": [
            { "from": "details", "on": "answered", "to": "is-live" },
            { "from": "is-live", "on": "yes", "to": "release" },
        ],
    })
}

fn one_command() -> Value {
    json!({
        "version": 1, "name": "flow", "links": [],
        "steps": { "test": { "type": "command", "run": "ls" } },
    })
}

/// A form with these fields alone, selected.
fn opened_with_fields(fields: &Value) -> Rig {
    let mut rig = open_with(&json!({
        "version": 5, "name": "flow", "links": [],
        "steps": { "a": { "type": "ask", "message": "m", "fields": fields } },
    }));
    rig.select_step("a");
    rig
}

fn opened_at_details() -> Rig {
    let mut rig = open_with(&flow());
    rig.select_step("details");
    rig
}

#[test]
fn a_form_is_made_by_keyboard() {
    let mut rig = open_with(&one_command());
    rig.tab_to(Role::Button, ADD_ASK);
    rig.press(Key::Enter);
    assert_eq!(rig.selected(), &Selection::Step("ask-1".to_string()));
    assert_eq!(rig.stored("/version"), 5);
    let first = json!({ "name": "answer", "type": "text", "required": true });
    assert_eq!(rig.stored("/steps/ask-1/fields"), json!([first]));

    rig.fill(MESSAGE, "Which one?");
    rig.press_on(Role::Button, ADD_FIELD);
    // The name of the new field has the keyboard at once.
    rig.press_with(CTRL, Key::A);
    rig.type_text("target");
    rig.press(Key::Enter);
    rig.fill("Label of field target", "Target");
    rig.choose("Type of field target", "Choice");
    rig.fill("Options of field target", "test\nlive");
    rig.choose("Starting value of field target", "live");
    rig.press_on(Role::CheckBox, "Field target is required");
    rig.fill("Help of field target", "Where it goes.");
    let second = json!({
        "name": "target", "label": "Target", "type": "choice", "help": "Where it goes.",
        "required": true, "default": "live", "options": ["test", "live"],
    });
    let made = json!({ "type": "ask", "message": "Which one?", "fields": [first, second] });
    assert_eq!(rig.stored("/steps/ask-1"), made);

    rig.press_on(Role::Button, "Move field target up");
    assert_eq!(rig.stored("/steps/ask-1/fields"), json!([second, first]));
    rig.choose("Starting value of field target", NO_STARTING_VALUE);
    assert_eq!(rig.stored("/steps/ask-1/fields/0/default"), Value::Null);
    rig.press_on(Role::Button, "Remove field answer");
    let fields = rig.stored("/steps/ask-1/fields");
    assert_eq!(fields.as_array().map(Vec::len), Some(1));
}

#[test]
fn a_form_is_changed_by_mouse() {
    let mut rig = opened_with_fields(&json!([
        { "name": "one", "type": "text" },
        { "name": "two", "type": "yes_no" },
    ]));
    let click = |rig: &mut Rig, role, label: &str| {
        rig.harness
            .get_by_role_and_label(role, label)
            .scroll_to_me();
        rig.harness.run_steps(20);
        let at = rig.node_rect(role, label).center();
        rig.press_at(at);
    };
    click(&mut rig, Role::Button, "Move field one down");
    assert_eq!(rig.stored("/steps/a/fields/1/name"), "one");
    click(&mut rig, Role::CheckBox, "Field two is ticked at first");
    assert_eq!(rig.stored("/steps/a/fields/0/default"), "yes");
    click(&mut rig, Role::ComboBox, "Type of field one");
    click(&mut rig, Role::MenuItem, "Number");
    assert_eq!(rig.stored("/steps/a/fields/1/type"), "number");
    click(&mut rig, Role::Button, "Remove field two");
    assert_eq!(rig.stored("/steps/a/fields/1"), Value::Null);
    click(&mut rig, Role::Button, ADD_FIELD);
    assert_eq!(rig.stored("/steps/a/fields/1/name"), "field-1");
}

#[test]
fn a_new_form_says_what_is_missing() {
    let mut rig = open_with(&one_command());
    rig.click(ADD_ASK);
    let issues = rig.document().issues();
    assert!(
        issues.iter().any(|issue| issue.message.contains("message")),
        "{issues:?}"
    );
}

#[test]
fn another_type_keeps_what_fits_in_one_undo_step() {
    let mut rig = opened_with_fields(&json!([{
        "name": "size", "type": "choice", "required": true, "default": "s",
        "options": ["s", "m"],
    }]));
    let before = rig.document().text().to_string();
    rig.choose("Type of field size", "Number");
    assert_eq!(
        rig.stored("/steps/a/fields/0"),
        json!({ "name": "size", "type": "number", "required": true })
    );
    rig.undo();
    assert_eq!(rig.document().text(), before);
    rig.choose("Type of field size", "Yes or no");
    let yes_no = json!({ "name": "size", "type": "yes_no" });
    assert_eq!(rig.stored("/steps/a/fields/0"), yes_no);
}

#[test]
fn a_renamed_field_is_renamed_in_prompts_and_conditions() {
    let mut rig = opened_at_details();
    for (from, to) in [("version", "number"), ("target", "place")] {
        rig.fill(&format!("Name of field {from}"), to);
        rig.press(Key::Enter);
    }
    assert_eq!(
        rig.stored("/steps/release/prompt"),
        "Release {{steps.details.answers.number}}"
    );
    assert_eq!(rig.stored("/steps/is-live/field"), "place");
    // One that is taken is refused where it is typed.
    rig.fill("Name of field place", "number");
    rig.press(Key::Enter);
    assert_eq!(rig.stored("/steps/details/fields/1/name"), "place");
    assert!(rig.document().unfinished().is_some());
}

/// What is typed and cannot be used yet belongs to the field, whatever it is called.
#[test]
fn an_unfinished_starting_value_follows_its_field() {
    let mut rig = opened_with_fields(&json!([
        { "name": "count", "type": "number" },
        { "name": "other", "type": "number" },
    ]));
    rig.fill("Starting value of field count", "8o");
    rig.fill("Name of field count", "amount");
    rig.press(Key::Enter);
    assert_eq!(rig.text_in("Starting value of field amount"), "8o");
    assert!(rig.document().unfinished().is_some());
    rig.press_on(Role::Button, "Remove field amount");
    assert!(
        rig.document().unfinished().is_none(),
        "it went with its field"
    );
}

#[test]
fn a_bad_starting_value_is_refused_in_the_field() {
    let mut rig = opened_with_fields(&json!([
        { "name": "count", "type": "number", "default": 3 },
    ]));
    let label = "Starting value of field count";
    for bad in ["8o", "1,5", "1."] {
        rig.fill(label, bad);
        assert_eq!(rig.stored("/steps/a/fields/0/default"), 3, "{bad}");
        assert_eq!(rig.text_in(label), bad);
        assert!(rig.says("Use a number such as 80 or 0.5"), "{bad}");
    }
    rig.fill(label, "");
    assert_eq!(rig.stored("/steps/a/fields/0/default"), Value::Null);
    assert!(rig.document().unfinished().is_none());
}

#[test]
fn a_21st_field_cannot_be_added() {
    let fields: Vec<_> = (1..MAX_FIELDS)
        .map(|at| json!({ "name": format!("f{at}"), "type": "text" }))
        .collect();
    let mut rig = opened_with_fields(&json!(fields));
    rig.press_on(Role::Button, ADD_FIELD);
    let count = |rig: &Rig| rig.stored("/steps/a/fields").as_array().map(Vec::len);
    assert_eq!(count(&rig), Some(MAX_FIELDS));
    assert!(rig.is_disabled(ADD_FIELD));
    assert!(rig.says(&format!("at most {MAX_FIELDS} fields")));
}

/// A name that a text still reads is not given to something new.
#[test]
fn a_name_that_an_answer_still_reads_is_not_used_again() {
    let mut flow = flow();
    flow["steps"]["release"]["prompt"] =
        json!("{{steps.ask-1.answers.x}} {{steps.details.answers.field-1}}");
    let mut rig = open_with(&flow);
    rig.select_step("details");
    rig.press_on(Role::Button, ADD_FIELD);
    assert_eq!(rig.stored("/steps/details/fields/2/name"), "field-2");
    rig.click(ADD_ASK);
    assert_eq!(rig.selected(), &Selection::Step("ask-2".to_string()));
}

#[test]
fn both_exits_can_be_linked() {
    let mut flow = flow();
    flow["links"] = json!([]);
    let mut rig = open_with(&flow);
    rig.select_step("details");
    for exit in ["answered", "declined"] {
        rig.choose(LINK_EXIT, exit);
        rig.press_on(Role::Button, ADD_LINK);
    }
    let links = rig.stored("/links").to_string();
    assert!(
        links.contains("answered") && links.contains("declined"),
        "{links}"
    );
}

#[test]
fn the_dry_run_offers_answered_and_declined_and_types_nothing() {
    let mut rig = open_with(&flow());
    rig.click(DRY_RUN);
    assert!(rig.says("What do we release?"));
    assert!(rig.says("Version: text, required"));
    assert!(rig.says("target: test or live"));
    assert!(rig.has_button("answered") && rig.has_button("declined"));
    assert!(!rig.is_shown("Version"), "nothing to fill in");
    rig.click("answered");
    assert!(rig.has_button("yes"), "goes on to the condition");
}

#[test]
fn the_start_dialog_and_a_proposal_list_the_fields() {
    let mut rig = open_with(&flow());
    rig.click(RUN);
    rig.settle();
    assert!(rig.app().workflow_question().is_some());
    assert!(rig.says("Version, target"));
    drop(rig);

    let mut rig = open_with(&one_command());
    rig.propose(&json!([{ "op": "add_step", "id": "a", "step": {
        "type": "ask", "message": "m",
        "fields": [{ "name": "version", "label": "Version", "type": "text" }],
    } }]));
    let items = rig.proposal().proposal.items().iter();
    let lines: Vec<_> = items.flat_map(effect_lines).map(|line| line.text).collect();
    assert!(
        lines.iter().any(|line| line.contains("Version")),
        "{lines:?}"
    );
}

#[test]
fn every_setting_has_a_name_for_a_screen_reader() {
    let rig = opened_at_details();
    for (role, name) in [
        (Role::TextInput, "Name of field version"),
        (Role::TextInput, "Label of field version"),
        (Role::ComboBox, "Type of field version"),
        (Role::TextInput, "Starting value of field version"),
        (Role::CheckBox, "Field version is required"),
        (Role::TextInput, "Help of field version"),
        (Role::MultilineTextInput, "Options of field target"),
        (Role::ComboBox, "Starting value of field target"),
        (Role::Button, "Move field version down"),
        (Role::Button, "Remove field target"),
    ] {
        rig.node_rect(role, name);
    }
    assert!(rig.is_disabled("Move field version up"), "it is the first");
    assert!(rig.is_disabled("Move field target down"), "it is the last");
}

/// The picture of a form in the editor, for a person to look at.
#[cfg(feature = "screenshots")]
#[test]
fn picture_of_a_form_in_the_editor() {
    let folder = crate::test_temp_root().join("screenshots/ask");
    std::fs::create_dir_all(&folder).expect("folder");
    let save = |mut rig: Rig, name: &str| {
        rig.harness.event(egui::Event::PointerGone);
        rig.harness.run_steps(20);
        let image = rig.harness.render().expect("the window is rendered");
        image
            .save(folder.join(name))
            .expect("the picture is written");
    };
    save(opened_at_details(), "editor.png");
    let mut rig = opened_at_details();
    rig.go_to(Role::MultilineTextInput, "Options of field target");
    save(rig, "editor-choice.png");
    let mut rig = open_with(&flow());
    rig.click(DRY_RUN);
    save(rig, "dry-run.png");
}

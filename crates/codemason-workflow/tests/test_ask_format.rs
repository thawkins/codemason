//! The file format of an Ask step, the placeholders that read its answers, and its
//! dry run.

use std::collections::BTreeMap;
use std::sync::Arc;

use codemason_workflow::{
    DryRun, DryStep, Edit, EditError, Exit, Field, FieldType, MAX_FIELDS, MAX_OPTIONS, Outcome,
    RunState, Severity, Step, With, Workflow, apply, needed_version, new_text, validate,
};
use serde_json::{Value, json};

use Exit::{Answered, Declined, Done};

fn ask(fields: Value) -> Value {
    json!({ "type": "ask", "message": "Which release?", "fields": fields })
}

/// A text field `version`, with `more` members.
fn field(more: Value) -> Value {
    let mut field = json!({ "name": "version", "type": "text" });
    for (key, member) in more.as_object().expect("an object") {
        field[key] = member.clone();
    }
    field
}

fn approval(message: &str) -> Value {
    json!({ "type": "approval", "message": message })
}

fn condition(value: &str, field: &str) -> Value {
    json!({
        "type": "condition", "value": value, "field": field, "compare": "is", "with": "stable",
    })
}

fn link(from: &str, on: &str, to: &str) -> Value {
    json!({ "from": from, "on": on, "to": to })
}

fn file(version: u32, steps: Value, links: Value) -> String {
    json!({
        "version": version,
        "name": "w",
        "inputs": { "x": { "default": "in" } },
        "roles": { "r": { "agent": "general" } },
        "steps": steps,
        "links": links,
    })
    .to_string()
}

fn parse(text: &str) -> Workflow {
    Workflow::parse(text).expect("test workflow parses")
}

fn messages(workflow: &Workflow, severity: Severity) -> Vec<String> {
    let issues = validate(workflow).into_iter();
    let issues = issues.filter(|issue| issue.severity == severity);
    issues.map(|issue| issue.message).collect()
}

fn errors(steps: Value, links: Value) -> Vec<String> {
    messages(&parse(&file(5, steps, links)), Severity::Error)
}

/// The errors of a file with one form of these fields.
fn errors_of(fields: Value) -> Vec<String> {
    errors(json!({ "details": ask(fields) }), json!([]))
}

/// The errors of the form `details` with the text field `version`, and `after` it.
fn errors_after(after: Value) -> Vec<String> {
    let steps = json!({ "details": ask(json!([field(json!({}))])), "after": after });
    errors(steps, json!([link("details", "answered", "after")]))
}

/// One error, which holds `part`.
#[track_caller]
fn assert_error(errors: &[String], part: &str) {
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(part), "{errors:?}");
}

#[track_caller]
fn assert_none(errors: &[String]) {
    assert!(errors.is_empty(), "{errors:?}");
}

/// The form in the design of the step.
fn example() -> Value {
    json!({
        "type": "ask",
        "message": "Which release is this? {{inputs.x}}",
        "fields": [
            { "name": "version", "label": "Version", "type": "text", "required": true },
            { "name": "testers", "label": "How many testers", "type": "number", "default": 3 },
            { "name": "channel", "type": "choice", "options": ["stable", "beta"], "required": true },
            { "name": "notes", "label": "Publish notes", "type": "yes_no", "default": "yes",
              "help": "In the changelog" },
        ],
    })
}

#[test]
fn a_form_is_read_and_written_back() {
    let workflow = parse(&file(5, json!({ "details": example() }), json!([])));
    assert_none(&messages(&workflow, Severity::Error));
    assert_none(&messages(&workflow, Severity::Warning));
    let step = &workflow.steps["details"];
    assert_eq!(step.kind(), "ask");
    assert_eq!(step.exits(), &[Answered, Declined][..]);
    let Step::Ask { message, fields } = step else {
        panic!("{step:?}");
    };
    assert_eq!(message, "Which release is this? {{inputs.x}}");
    let names: Vec<&str> = fields.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names, ["version", "testers", "channel", "notes"]);
    let labels: Vec<&str> = fields.iter().map(Field::shown_label).collect();
    assert_eq!(
        labels,
        ["Version", "How many testers", "channel", "Publish notes"]
    );
    let kinds: Vec<FieldType> = fields.iter().map(|it| it.kind).collect();
    use FieldType::{Choice, Number, Text, YesNo};
    assert_eq!(kinds, [Text, Number, Choice, YesNo]);
    assert_eq!(fields[1].default, Some(With::Number(3.into())));
    assert_eq!(fields[2].options, ["stable", "beta"]);
    // Nothing is added to what a person left out.
    assert_eq!(serde_json::to_value(step).expect("written"), example());
}

#[test]
fn both_exits_have_a_name() {
    for (exit, name) in [(Answered, "answered"), (Declined, "declined")] {
        assert_eq!(exit.as_str(), name);
        assert_eq!(Exit::parse(name), Some(exit));
    }
    let steps = json!({ "details": example(), "b": approval("x") });
    assert_error(
        &errors(steps, json!([link("details", "approved", "b")])),
        "ask step `details` has no exit `approved`",
    );
}

#[test]
fn an_older_file_with_a_form_says_how_to_fix_it() {
    for version in 1..=4 {
        let workflow = parse(&file(version, json!({ "details": example() }), json!([])));
        assert_eq!(needed_version(&workflow), 5);
        let errors = messages(&workflow, Severity::Error);
        assert_error(&errors, "an ask step needs a newer file format");
        assert_error(&errors, r#"set "version" to 5"#);
    }
}

#[test]
fn the_first_form_raises_the_version_and_deleting_it_does_not_lower_it() {
    let workflow = parse(&file(5, json!({ "details": example() }), json!([])));
    let add = Edit::AddStep {
        id: "details".into(),
        step: workflow.steps["details"].clone(),
        role: None,
        at: None,
    };
    let added = apply(&new_text("n"), &add).expect("added");
    assert_eq!(parse(&added.text).version, 5);
    let id = "details".into();
    let deleted = apply(&added.text, &Edit::DeleteStep { id }).expect("deleted");
    assert_eq!(parse(&deleted.text).version, 5);
}

#[test]
fn a_form_has_1_to_20_fields() {
    let many = |count: usize| -> Value {
        let fields = (0..count).map(|n| field(json!({ "name": format!("f{n}") })));
        fields.collect()
    };
    assert_eq!(MAX_FIELDS, 20);
    assert_error(&errors_of(many(0)), "needs 1 to 20 fields");
    assert_error(&errors_of(many(21)), "needs 1 to 20 fields");
    assert_none(&errors_of(many(1)));
    assert_none(&errors_of(many(20)));
}

#[test]
fn a_name_is_valid_and_used_once() {
    for name in ["", "Version", "a b", "a.b"] {
        assert_error(
            &errors_of(json!([field(json!({ "name": name }))])),
            &format!("field name `{name}` must be lowercase letters, digits, - or _"),
        );
    }
    let same = json!([field(json!({})), field(json!({})), field(json!({}))]);
    assert_error(
        &errors_of(same),
        "field name `version` is used more than once",
    );
}

#[test]
fn a_choice_has_2_to_50_different_options() {
    let choice = |options: Value| {
        errors_of(json!([field(
            json!({ "type": "choice", "options": options })
        )]))
    };
    let many = |count: usize| -> Value { (0..count).map(|n| json!(format!("o{n}"))).collect() };
    assert_eq!(MAX_OPTIONS, 50);
    assert_none(&choice(many(2)));
    assert_none(&choice(many(50)));
    for options in [many(0), many(1), many(51)] {
        assert_error(&choice(options), "field `version` needs 2 to 50 options");
    }
    assert_error(
        &choice(json!(["a", " "])),
        "field `version` has an empty option",
    );
    assert_error(
        &choice(json!(["a", "b", "a"])),
        "field `version` has the option `a` more than once",
    );
    let text = json!([field(json!({ "options": ["a", "b"] }))]);
    assert_error(&errors_of(text), "only a choice has options");
}

#[test]
fn a_default_fits_its_field() {
    let errors = |kind: &str, default: Value| {
        let mut it = field(json!({ "type": kind, "default": default }));
        if kind == "choice" {
            it["options"] = json!(["stable", "beta"]);
        }
        errors_of(json!([it]))
    };
    for (kind, good) in [
        ("text", json!("1.0")),
        ("number", json!(0.5)),
        ("choice", json!("beta")),
        ("yes_no", json!("no")),
    ] {
        assert_none(&errors(kind, good));
    }
    for (kind, bad) in [
        ("text", json!(3)),
        ("text", json!("x".repeat(32 * 1024 + 1))),
        ("number", json!("3")),
        ("number", json!(1e300)),
        ("choice", json!("Beta")),
        ("choice", json!(1)),
        ("yes_no", json!("maybe")),
    ] {
        assert_error(&errors(kind, bad), "default of field `version`");
    }
}

#[test]
fn yes_no_is_never_required() {
    let yes_no = json!([field(json!({ "type": "yes_no", "required": true }))]);
    assert_error(&errors_of(yes_no), "always has an answer");
}

#[test]
fn fixed_texts_have_no_placeholder() {
    for more in [
        json!({ "label": "{{inputs.x}}" }),
        json!({ "help": "{{inputs.x}}" }),
        json!({ "default": "{{inputs.x}}" }),
        json!({ "type": "choice", "options": ["a", "{{inputs.x}}"] }),
    ] {
        assert_error(
            &errors_of(json!([field(more)])),
            "templates (`{{`) are not allowed in the fields of a form",
        );
    }
}

#[test]
fn an_empty_message_is_a_warning() {
    let mut step = ask(json!([field(json!({}))]));
    step["message"] = json!(" ");
    let workflow = parse(&file(5, json!({ "details": step }), json!([])));
    assert_none(&messages(&workflow, Severity::Error));
    assert_error(&messages(&workflow, Severity::Warning), "message is empty");
}

#[test]
fn an_answer_is_named_by_step_and_field() {
    let after = |placeholder: &str| errors_after(approval(placeholder));
    assert_none(&after("{{steps.details.answers.version}}"));
    assert_none(&after("{{steps.details.output}}"));
    assert_error(
        &after("{{steps.nope.answers.version}}"),
        "unknown step `nope`",
    );
    assert_error(
        &after("{{steps.details.answers.nope}}"),
        "step `details` has no field `nope`",
    );
    for bad in [
        "{{steps.details.answers.}}",
        "{{steps.details.answers.a.b}}",
        "{{steps.details.answers}}",
    ] {
        assert_error(&after(bad), "unknown placeholder");
    }
    let command = json!({ "type": "command", "run": "x" });
    let steps = json!({ "a": command, "b": approval("{{steps.a.answers.version}}") });
    assert_error(
        &errors(steps, json!([link("a", "done", "b")])),
        "step `a` does not ask for answers",
    );
    let steps = json!({ "details": example(), "b": approval("{{steps.details.answers.notes}}") });
    assert_error(&errors(steps, json!([])), "neither comes before this step");
}

#[test]
fn a_command_gets_no_answer() {
    let command = json!({ "type": "command", "run": "echo {{steps.details.answers.version}}" });
    assert_error(&errors_after(command), "not allowed in run");
}

#[test]
fn a_single_answer_is_no_value_or_list() {
    let answer = "{{steps.details.answers.version}}";
    assert_error(
        &errors_after(condition(answer, "version")),
        "value must be one placeholder",
    );
    let each = json!({ "type": "foreach", "items": answer, "max_items": 3, "run": "x" });
    assert_error(&errors_after(each), "items must be one placeholder");
}

#[test]
fn a_condition_on_an_unknown_answer_is_an_error() {
    let output = "{{steps.details.output}}";
    assert_none(&errors_after(condition(output, "version")));
    assert_error(
        &errors_after(condition(output, "nope")),
        "step `details` has no field `nope`",
    );
}

/// The form, a prompt that reads it, conditions on it and on another form.
fn used() -> String {
    let steps = json!({
        "details": ask(json!([
            { "name": "version", "type": "text" },
            { "name": "channel", "type": "text" },
        ])),
        "other": ask(json!([field(json!({}))])),
        "read": approval(
            "{{steps.details.answers.version}} {{steps.other.answers.version}} \
             {{steps.details.answers.channel}}"
        ),
        "c": condition("{{steps.details.output}}", "version"),
        "d": condition("{{steps.other.output}}", "version"),
    });
    let links = json!([
        link("details", "answered", "other"),
        link("other", "answered", "read"),
        link("read", "approved", "c"),
        link("c", "yes", "d"),
    ]);
    let text = file(5, steps, links);
    assert_none(&messages(&parse(&text), Severity::Error));
    text
}

fn message_of(workflow: &Workflow, step: &str) -> String {
    match &workflow.steps[step] {
        Step::Approval { message } => message.clone(),
        other => panic!("{other:?}"),
    }
}

fn field_of(workflow: &Workflow, step: &str) -> Option<String> {
    match &workflow.steps[step] {
        Step::Condition { field, .. } => field.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn renaming_a_step_renames_it_in_answers() {
    let (from, to) = ("details".into(), "release".into());
    let edited = apply(&used(), &Edit::RenameStep { from, to }).expect("renamed");
    let workflow = parse(&edited.text);
    assert_eq!(
        message_of(&workflow, "read"),
        "{{steps.release.answers.version}} {{steps.other.answers.version}} \
         {{steps.release.answers.channel}}"
    );
    assert_none(&messages(&workflow, Severity::Error));
}

fn rename_field(text: &str, from: &str, to: &str) -> Result<Workflow, EditError> {
    let edit = Edit::RenameField {
        step: "details".into(),
        from: from.into(),
        to: to.into(),
    };
    apply(text, &edit).map(|edited| parse(&edited.text))
}

#[test]
fn renaming_a_field_renames_it_everywhere_in_one_edit() {
    let workflow = rename_field(&used(), "version", "number").expect("renamed");
    assert_eq!(
        message_of(&workflow, "read"),
        "{{steps.details.answers.number}} {{steps.other.answers.version}} \
         {{steps.details.answers.channel}}"
    );
    assert_eq!(field_of(&workflow, "c").as_deref(), Some("number"));
    assert_eq!(field_of(&workflow, "d").as_deref(), Some("version"));
    assert_none(&messages(&workflow, Severity::Error));
}

#[test]
fn a_field_cannot_get_a_bad_name() {
    let refused = |from, to| rename_field(&used(), from, to).expect_err("refused");
    assert!(matches!(refused("version", "channel"), EditError::Taken(_)));
    assert!(matches!(refused("version", "a b"), EditError::InvalidId(_)));
    assert!(matches!(refused("nope", "a"), EditError::Unknown(_)));
    let same = rename_field(&used(), "version", "version").expect("no change");
    assert_eq!(same, parse(&used()));
}

#[test]
fn a_deleted_field_leaves_its_uses() {
    let mut workflow = parse(&used());
    let Some(Step::Ask { fields, .. }) = workflow.steps.get_mut("details") else {
        panic!("a form");
    };
    fields.remove(0);
    let edit = Edit::SetStep {
        id: "details".into(),
        step: workflow.steps["details"].clone(),
    };
    let edited = parse(&apply(&used(), &edit).expect("made").text);
    assert!(message_of(&edited, "read").contains("{{steps.details.answers.version}}"));
    let errors = messages(&edited, Severity::Error);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|it| it.contains("has no field `version`"))
    );
}

#[test]
fn an_unlinked_answered_ends_well_and_declined_fails() {
    for exit in [Answered, Declined] {
        let workflow = parse(&file(5, json!({ "details": example() }), json!([])));
        let mut run = RunState::new(Arc::new(workflow));
        run.apply("details", exit).expect("applied");
        let expected = match exit {
            Declined => Outcome::Failed {
                step: "details".into(),
                exit,
            },
            _ => Outcome::Completed,
        };
        assert_eq!(run.outcome(), Some(expected));
    }
}

#[test]
fn the_dry_run_asks_for_the_exit_and_counts_no_agent_and_no_place() {
    let agent = json!({ "type": "agent", "role": "r", "prompt": "p" });
    let steps = json!({
        "a": agent,
        "b": agent,
        "details": example(),
        "read": approval("{{steps.details.answers.version}}!"),
        "sorry": approval("{{steps.details.answers.version}}!"),
    });
    let links = json!([
        link("details", "answered", "read"),
        link("details", "declined", "sorry"),
    ]);
    let mut workflow = parse(&file(5, steps, links));
    workflow.limits.parallel = 1;
    let mut run = DryRun::new(Arc::new(workflow));
    assert_eq!(run.open_steps(), ["a", "details"]);
    assert_eq!(run.step("details"), DryStep::Waiting);
    assert_eq!(run.step("b"), DryStep::Queued);
    assert_eq!(run.agent_starts(), 1);
    let text = |run: &DryRun, step: &str| {
        let text = run.text(step, &BTreeMap::new()).expect("a good template");
        text.expect("a text")
    };
    assert_eq!(text(&run, "details"), "Which release is this? in");
    let mut declined = run.clone();
    run.choose("details", Answered).expect("chosen");
    assert_eq!(text(&run, "read"), "(answer version of details)!");
    declined.choose("details", Declined).expect("chosen");
    assert_eq!(text(&declined, "sorry"), "(step details was declined)!");
    run.choose("a", Done).expect("chosen");
    assert_eq!(run.step("b"), DryStep::Running);
}

#[test]
fn another_type_keeps_what_still_fits() {
    let field: Field = serde_json::from_value(json!({
        "name": "size", "label": "Size", "type": "text", "help": "h", "required": true,
        "default": "option-2",
    }))
    .expect("field");
    let as_json = |field: Field| serde_json::to_value(field).expect("JSON");
    let choice = field.with_type(FieldType::Choice);
    assert_eq!(
        as_json(choice.clone()),
        json!({
            "name": "size", "label": "Size", "type": "choice", "help": "h", "required": true,
            "default": "option-2", "options": ["option-1", "option-2"],
        })
    );
    let number = choice.clone().with_type(FieldType::Number);
    assert_eq!(
        as_json(number),
        json!({ "name": "size", "label": "Size", "type": "number", "help": "h", "required": true })
    );
    let yes_no = choice.with_type(FieldType::YesNo);
    assert_eq!(
        as_json(yes_no),
        json!({ "name": "size", "label": "Size", "type": "yes_no", "help": "h" })
    );
}

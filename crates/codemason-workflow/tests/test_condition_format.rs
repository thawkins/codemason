//! The file format of a condition, what may follow it, and its dry run.

use std::collections::BTreeMap;
use std::sync::Arc;

use codemason_workflow::{
    Compare, DryRun, DryStep, Edit, Exit, Outcome, ParseError, RunState, Severity, Step, With,
    Workflow, apply, condition_words, needed_version, new_text, validate,
};
use serde_json::{Value, json};

use Exit::{Contradicted, Done, No, Uncertain, Yes};

/// A condition on `value` with `more` members in place of `is` and `ok`.
fn condition(value: &str, more: Value) -> Value {
    let mut step = json!({ "type": "condition", "value": value, "compare": "is", "with": "ok" });
    for (key, member) in more.as_object().expect("an object") {
        step[key] = member.clone();
    }
    step
}

fn command() -> Value {
    json!({ "type": "command", "run": "x" })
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

/// The errors of a version 4 file with these steps.
fn errors(steps: Value, links: Value) -> Vec<String> {
    messages(&parse(&file(4, steps, links)), Severity::Error)
}

/// The errors of a file with one condition on the input.
fn errors_with(more: Value) -> Vec<String> {
    errors(
        json!({ "c": condition("{{inputs.x}}", more) }),
        Value::Array(Vec::new()),
    )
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

#[test]
fn a_condition_is_read_and_written_back() {
    for (with, is) in [
        (json!("ok"), With::Text("ok".into())),
        (json!(80), With::Number(80.into())),
        (
            json!(0.5),
            With::Number(serde_json::Number::from_f64(0.5).expect("finite")),
        ),
    ] {
        let more = json!({ "field": "coverage.lines", "with": with });
        let steps = json!({ "enough": condition("{{inputs.x}}", more) });
        let workflow = parse(&file(4, steps, json!([])));
        let step = &workflow.steps["enough"];
        assert_eq!(
            *step,
            Step::Condition {
                value: "{{inputs.x}}".into(),
                field: Some("coverage.lines".into()),
                compare: Compare::Is,
                with: is,
            }
        );
        assert_eq!(step.kind(), "condition");
        assert_eq!(step.exits(), &[Yes, No, Uncertain][..]);
        assert_none(&messages(&workflow, Severity::Error));
        let written = serde_json::to_string(&workflow).expect("written");
        assert_eq!(parse(&written), workflow);
    }
    let without = parse(&file(
        4,
        json!({ "c": condition("{{inputs.x}}", json!({})) }),
        json!([]),
    ));
    let written = serde_json::to_string(&without).expect("written");
    assert!(!written.contains("\"field\""), "{written}");
}

#[test]
fn every_comparison_has_a_name_in_the_file_and_words() {
    let names = [
        ("is", "is"),
        ("is_not", "is not"),
        ("contains", "contains"),
        ("not_contains", "does not contain"),
        ("more_than", "is more than"),
        ("at_least", "is at least"),
        ("less_than", "is less than"),
        ("at_most", "is at most"),
    ];
    assert_eq!(Compare::ALL.len(), names.len());
    for (compare, (name, words)) in Compare::ALL.into_iter().zip(names) {
        assert_eq!(serde_json::to_value(compare).expect("a name"), json!(name));
        assert_eq!(compare.words(), words);
    }
}

#[test]
fn a_condition_reads_as_words() {
    let number = With::Number(80.into());
    let text = With::Text("ok".into());
    let output = "{{steps.test.output}}";
    assert_eq!(
        condition_words(output, Some("coverage.lines"), Compare::AtLeast, &number),
        "coverage.lines is at least 80"
    );
    assert_eq!(
        condition_words(output, None, Compare::Is, &text),
        "output of test is \"ok\""
    );
    assert_eq!(
        condition_words("{{inputs.branch}}", None, Compare::NotContains, &text),
        "input branch does not contain \"ok\""
    );
    assert_eq!(
        condition_words("", None, Compare::Is, &text),
        "no value is \"ok\""
    );
}

#[test]
fn an_older_file_with_a_condition_says_how_to_fix_it() {
    for version in [1, 2, 3] {
        let steps = json!({ "c": condition("{{inputs.x}}", json!({})) });
        let workflow = parse(&file(version, steps, json!([])));
        assert_eq!(needed_version(&workflow), 4);
        let errors = messages(&workflow, Severity::Error);
        assert_error(&errors, "a condition step needs a newer file format");
        assert_error(&errors, r#"set "version" to 4"#);
    }
}

#[test]
fn the_first_condition_raises_the_version_and_deleting_it_does_not_lower_it() {
    let steps = json!({ "c": condition("{{inputs.x}}", json!({})) });
    let step = parse(&file(4, steps, json!([]))).steps["c"].clone();
    let add = Edit::AddStep {
        id: "c".into(),
        step,
        role: None,
        at: None,
    };
    let added = apply(&new_text("n"), &add).expect("added");
    assert_eq!(parse(&added.text).version, 4);
    let delete = Edit::DeleteStep { id: "c".into() };
    let deleted = apply(&added.text, &delete).expect("deleted");
    assert_eq!(parse(&deleted.text).version, 4);
}

#[test]
fn value_is_exactly_one_placeholder() {
    for value in ["", "x {{inputs.x}}", "{{inputs.x}}{{inputs.x}}", "{{item}}"] {
        let steps = json!({ "c": condition(value, json!({})) });
        assert_error(&errors(steps, json!([])), "value must be one placeholder");
    }
}

#[test]
fn value_follows_the_order_of_steps() {
    let steps = json!({ "a": command(), "c": condition("{{steps.a.output}}", json!({})) });
    assert_none(&errors(steps.clone(), json!([link("a", "done", "c")])));
    assert_error(&errors(steps, json!([])), "neither comes before this step");
    let unknown = json!({ "c": condition("{{inputs.y}}", json!({})) });
    assert_error(&errors(unknown, json!([])), "unknown input `y`");
}

#[test]
fn with_has_no_placeholder() {
    assert_error(
        &errors_with(json!({ "with": "{{inputs.x}}" })),
        "templates (`{{`) are not allowed in with",
    );
}

#[test]
fn comparing_sizes_needs_a_number() {
    for compare in ["more_than", "at_least", "less_than", "at_most"] {
        let text = json!({ "compare": compare, "with": "80" });
        assert_error(&errors_with(text), "needs a number");
        assert_none(&errors_with(json!({ "compare": compare, "with": 80 })));
    }
}

#[test]
fn contains_needs_a_text_that_is_not_empty() {
    for compare in ["contains", "not_contains"] {
        for with in [json!(""), json!("  "), json!(80)] {
            let bad = json!({ "compare": compare, "with": with });
            assert_error(&errors_with(bad), "needs a text that is not empty");
        }
        assert_none(&errors_with(json!({ "compare": compare })));
    }
    assert_none(&errors_with(json!({ "with": "" })));
}

#[test]
fn a_number_over_64_bits_is_an_error() {
    let text = file(
        4,
        json!({ "c": condition("{{inputs.x}}", json!({ "with": 7 })) }),
        json!([]),
    );
    let long = text.replace("\"with\":7", "\"with\":18446744073709551616");
    assert_error(
        &messages(&parse(&long), Severity::Error),
        "too large to compare exactly",
    );
    let most = text.replace("\"with\":7", "\"with\":18446744073709551615");
    assert_none(&messages(&parse(&most), Severity::Error));
}

#[test]
fn a_field_has_no_empty_name() {
    for field in ["", "a..b", ".a", "a.", " "] {
        assert_error(
            &errors_with(json!({ "field": field })),
            "field must be names separated by",
        );
    }
    assert_none(&errors_with(json!({ "field": "a.b c.0" })));
}

#[test]
fn an_unknown_compare_or_a_with_of_another_kind_is_not_read() {
    for more in [
        json!({ "compare": "equals" }),
        json!({ "with": true }),
        json!({ "with": null }),
    ] {
        let steps = json!({ "c": condition("{{inputs.x}}", more) });
        let error = Workflow::parse(&file(4, steps, json!([]))).expect_err("refused");
        assert!(matches!(error, ParseError::Json(_)), "{error}");
    }
}

#[test]
fn renaming_a_step_or_input_renames_it_in_value() {
    let steps = json!({
        "a": command(),
        "c": condition("{{steps.a.output}}", json!({})),
        "d": condition("{{inputs.x}}", json!({})),
    });
    let text = file(4, steps, json!([link("a", "done", "c")]));
    let (from, to) = ("a".into(), "test".into());
    let step = apply(&text, &Edit::RenameStep { from, to }).expect("renamed");
    assert!(step.text.contains("{{steps.test.output}}"), "{}", step.text);
    let (from, to) = ("x".into(), "branch".into());
    let input = apply(&text, &Edit::RenameInput { from, to }).expect("renamed");
    assert!(input.text.contains("{{inputs.branch}}"), "{}", input.text);
}

#[test]
fn a_condition_has_no_exit_done() {
    let steps = json!({ "c": condition("{{inputs.x}}", json!({})), "b": command() });
    assert_error(
        &errors(steps, json!([link("c", "done", "b")])),
        "condition step `c` has no exit `done`",
    );
}

fn state(steps: Value, links: Value) -> RunState {
    let workflow = parse(&file(4, steps, links));
    assert_none(&messages(&workflow, Severity::Error));
    RunState::new(Arc::new(workflow))
}

#[test]
fn an_unlinked_yes_or_no_ends_well_and_uncertain_fails() {
    for exit in [Yes, No, Uncertain] {
        let steps = json!({ "c": condition("{{inputs.x}}", json!({})) });
        let mut run = state(steps, json!([]));
        run.apply("c", exit).expect("applied");
        let expected = match exit {
            Uncertain => Outcome::Failed {
                step: "c".into(),
                exit,
            },
            _ => Outcome::Completed,
        };
        assert_eq!(run.outcome(), Some(expected));
    }
}

/// Two conditions, and the step `go` after both have answered.
fn both(links: Value, first: Exit, second: Exit) -> Vec<String> {
    let steps = json!({
        "c": condition("{{inputs.x}}", json!({})),
        "d": condition("{{inputs.x}}", json!({})),
        "go": command(),
    });
    let mut run = state(steps, links);
    run.apply("c", first).expect("applied");
    if run.active().contains(&"d".to_string()) {
        run.apply("d", second).expect("applied");
    }
    run.active()
}

#[test]
fn and_is_a_row_of_two() {
    for (first, second, goes) in [
        (Yes, Yes, true),
        (Yes, No, false),
        (No, Yes, false),
        (No, No, false),
    ] {
        let links = json!([link("c", "yes", "d"), link("d", "yes", "go")]);
        assert_eq!(!both(links, first, second).is_empty(), goes);
    }
}

#[test]
fn or_is_two_links_to_one_step() {
    for (first, second, goes) in [
        (Yes, Yes, true),
        (Yes, No, true),
        (No, Yes, true),
        (No, No, false),
    ] {
        let links = json!([
            link("c", "no", "d"),
            link("c", "yes", "go"),
            link("d", "yes", "go"),
        ]);
        assert_eq!(!both(links, first, second).is_empty(), goes);
    }
}

#[test]
fn a_condition_in_a_loop_is_decided_again() {
    let steps = json!({
        "a": command(),
        "c": condition("{{steps.a.output}}", json!({})),
        "k": { "type": "check", "run": "x", "repeat": { "from": "a", "max_attempts": 2 } },
    });
    let links = json!([link("a", "done", "c"), link("c", "yes", "k")]);
    let mut run = state(steps, links);
    for (step, exit) in [("a", Done), ("c", Yes), ("k", Contradicted), ("a", Done)] {
        run.apply(step, exit).expect("applied");
    }
    assert_eq!(run.active(), ["c"]);
}

#[test]
fn the_dry_run_asks_for_the_exit_and_counts_no_agent_and_no_place() {
    let agent = json!({ "type": "agent", "role": "r", "prompt": "p" });
    let steps = json!({
        "a": agent,
        "b": agent,
        "c": condition("{{inputs.x}}", json!({})),
        "d": condition("{{inputs.x}}", json!({})),
    });
    let mut workflow = parse(&file(4, steps, json!([])));
    workflow.limits.parallel = 1;
    let mut run = DryRun::new(Arc::new(workflow));
    assert_eq!(run.open_steps(), ["a", "c", "d"]);
    assert_eq!(run.step("b"), DryStep::Queued);
    assert_eq!(run.agent_starts(), 1);
    let text = run.text("c", &BTreeMap::new()).expect("a good template");
    assert_eq!(text.as_deref(), Some("input x is \"ok\""));
    run.choose("c", No).expect("chosen");
    assert_eq!(run.step("c"), DryStep::Finished(No));
    assert_eq!(run.step("b"), DryStep::Queued);
    run.choose("a", Done).expect("chosen");
    assert_eq!(run.step("b"), DryStep::Running);
}

/// The warnings about steps in parallel, for the condition `c`, the commands `a`
/// to `f`, and these links.
fn parallel_warnings(links: Value) -> Vec<String> {
    let mut steps = json!({ "c": condition("{{inputs.x}}", json!({})) });
    for link in links.as_array().expect("links") {
        for end in ["from", "to"] {
            let id = link[end].as_str().expect("an id");
            if id != "c" {
                steps[id] = command();
            }
        }
    }
    let mut warnings = messages(&parse(&file(4, steps, links)), Severity::Warning);
    warnings.retain(|warning| warning.contains("in parallel"));
    warnings
}

#[test]
fn steps_behind_yes_and_no_give_no_warning() {
    let near = json!([link("c", "yes", "a"), link("c", "no", "b")]);
    assert_eq!(parallel_warnings(near), [""; 0]);
    let far = json!([
        link("c", "yes", "a"),
        link("a", "done", "d"),
        link("a", "failed", "d"),
        link("c", "no", "b"),
        link("b", "done", "e"),
        link("c", "uncertain", "f"),
    ]);
    assert_eq!(parallel_warnings(far), [""; 0]);
}

#[test]
fn steps_behind_the_same_answer_give_the_warning() {
    let links = json!([link("c", "yes", "a"), link("c", "yes", "b")]);
    assert_eq!(parallel_warnings(links).len(), 1);
}

#[test]
fn a_step_behind_both_answers_gives_the_warning_with_a_parallel_one() {
    let links = json!([
        link("c", "yes", "a"),
        link("c", "no", "a"),
        link("c", "no", "b"),
    ]);
    assert_eq!(parallel_warnings(links).len(), 1);
}

#[test]
fn a_step_that_can_also_start_without_the_condition_gives_the_warning() {
    let links = json!([
        link("d", "done", "a"),
        link("d", "done", "c"),
        link("c", "yes", "a"),
        link("c", "no", "b"),
    ]);
    let warnings = parallel_warnings(links);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`a` and `b`"), "{warnings:?}");
}

#[test]
fn steps_behind_a_check_keep_the_warning() {
    let steps = json!({
        "a": command(),
        "b": command(),
        "k": { "type": "check", "run": "x" },
    });
    let links = json!([link("k", "confirmed", "a"), link("k", "contradicted", "b")]);
    let warnings = messages(&parse(&file(4, steps, links)), Severity::Warning);
    assert!(warnings.iter().any(|it| it.contains("in parallel")));
}

/// The first answer can still have a step at work when the second one comes.
#[test]
fn a_condition_that_a_loop_decides_again_keeps_the_warning() {
    for from in ["c", "d"] {
        let steps = json!({
            "d": command(),
            "c": condition("{{inputs.x}}", json!({})),
            "a": command(),
            "b": command(),
            "k": { "type": "check", "run": "x", "repeat": { "from": from, "max_attempts": 2 } },
        });
        let links = json!([
            link("d", "done", "c"),
            link("c", "yes", "a"),
            link("c", "yes", "k"),
            link("c", "no", "b"),
        ]);
        let warnings = messages(&parse(&file(4, steps, links)), Severity::Warning);
        assert!(warnings.iter().any(|it| it.contains("`a` and `b`")));
    }
}

/// The file keeps how a person wrote a number, as it does for every other one.
#[test]
fn a_number_written_in_another_way_is_no_change() {
    for (written, set) in [("80", json!(80.0)), ("80.0", json!(80)), ("8e1", json!(80))] {
        let step = r#"{"type":"condition","value":"{{inputs.x}}","compare":"is","with":WITH}"#;
        let text = file(4, json!({ "c": {} }), json!([]));
        let text = text.replace(
            r#""c":{}"#,
            &format!("\"c\":{}", step.replace("WITH", written)),
        );
        let step = condition("{{inputs.x}}", json!({ "with": set }));
        let edit = Edit::SetStep {
            id: "c".into(),
            step: serde_json::from_value(step).expect("a step"),
        };
        let edited = apply(&text, &edit).expect("made");
        assert_eq!(edited.text, text, "{written}");
    }
    // Numbers that are not the same stay apart.
    let with = |text: &str| serde_json::from_str::<With>(text).expect("a number");
    assert_ne!(with("9007199254740993"), with("9007199254740992"));
    assert_ne!(with("9007199254740993"), with("9007199254740992.0"));
    assert_ne!(with("0.5"), with("0"));
    assert_ne!(with("80"), With::Text("80".into()));
}

#[test]
fn a_typed_number_is_taken_in_its_shortest_form() {
    let number = |text| match With::number(text) {
        Some(With::Number(number)) => Some(number.to_string()),
        Some(With::Text(_)) | None => None,
    };
    for (typed, taken) in [
        ("80", "80"),
        ("80.0", "80"),
        (" 8e1 ", "80"),
        ("1.50", "1.5"),
    ] {
        assert_eq!(number(typed).as_deref(), Some(taken));
    }
    for bad in ["", "1.", "x", "1,5", "18446744073709551616"] {
        assert_eq!(number(bad), None, "{bad}");
    }
}

#[test]
fn with_follows_the_comparison() {
    let text = || With::Text("8e1".into());
    let number = || With::Number(5.into());
    assert_eq!(text().fitted(Compare::AtLeast), With::Number(80.into()));
    assert_eq!(text().fitted(Compare::Is), text());
    assert_eq!(number().fitted(Compare::Contains), With::Text("5".into()));
    assert_eq!(number().fitted(Compare::IsNot), number());
    let none = With::Text("open".into()).fitted(Compare::LessThan);
    assert_eq!(none, With::Number(0.into()));
}

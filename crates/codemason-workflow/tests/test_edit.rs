//! Tests for `apply`: an edit changes its own part of a workflow's text only.

use std::collections::BTreeMap;

use codemason_workflow::{
    Edit, EditError, Edited, Exit, Input, Limits, Link, Reference, Repeat, Role, SpliceError, Step,
    Workflow, apply, free_id, new_text, rename_references, validate,
};
use serde_json::json;

/// A valid workflow, laid out by hand. `ask` has no position.
const BASE: &str = r#"{
  "version": 1,
  "name": "demo",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" }
  },
  "steps": {
    "test": { "run": "cargo nextest run", "type": "command" },
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Build {{inputs.goal}} after {{steps.review.output}}"
    },

    "review": {
      "type": "check",
      "role": "builder", "prompt": "Check {{steps.build.output}} for {{inputs.goal}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "ask": { "type": "approval", "message": "Keep {{steps.build.output}}?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "to": "review", "from": "test", "on": "done" },
    { "from": "review", "on": "confirmed", "to": "ask" }
  ],
  "layout": { "build": [0, 0], "test": [240,0], "review": [480, 0] }
}
"#;

/// `text` after `edit`, which must succeed.
fn edited(text: &str, edit: &Edit) -> String {
    let Edited { text, workflow } = apply(text, edit).unwrap_or_else(|e| panic!("{edit:?}: {e}"));
    assert_eq!(Workflow::parse(&text).unwrap(), workflow);
    text
}

/// `text` with each pair replaced; the first of a pair must occur exactly once.
fn with(text: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(text.to_string(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from} in\n{text}");
        text.replacen(from, to, 1)
    })
}

/// Members as text, in the order `serde_json` writes them. That order depends
/// on its `preserve_order` feature, which other crates of the workspace turn on.
fn members(separator: &str, members: &[&str]) -> String {
    let mut members = members.to_vec();
    if json!({"b": 0, "a": 0}).to_string().starts_with(r#"{"a""#) {
        members.sort_unstable();
    }
    members.join(separator)
}

fn link(from: &str, on: Exit, to: &str) -> Link {
    Link {
        from: from.into(),
        on,
        to: to.into(),
    }
}

fn role(agent: &str) -> Role {
    Role {
        agent: agent.into(),
        model: None,
    }
}

fn approval(message: &str) -> Step {
    Step::Approval {
        message: message.into(),
    }
}

fn add(id: &str, step: Step, at: Option<[f64; 2]>) -> Edit {
    Edit::AddStep {
        id: id.into(),
        step,
        role: None,
        at,
    }
}

fn delete_step(id: &str) -> Edit {
    Edit::DeleteStep { id: id.into() }
}

fn rename_step(from: &str, to: &str) -> Edit {
    Edit::RenameStep {
        from: from.into(),
        to: to.into(),
    }
}

fn move_steps(steps: &[(&str, [f64; 2])]) -> Edit {
    Edit::MoveSteps(steps.iter().map(|(id, at)| ((*id).into(), *at)).collect())
}

#[test]
fn add_step_writes_the_step_its_role_and_its_position() {
    let step = Step::Agent {
        role: "worker".into(),
        prompt: String::new(),
        timeout_secs: None,
    };
    let edit = Edit::AddStep {
        id: "agent-1".into(),
        step,
        role: Some(("worker".into(), role("general"))),
        at: Some([719.6, -0.4]),
    };
    let written = members(
        ", ",
        &[
            r#""type": "agent""#,
            r#""role": "worker""#,
            r#""prompt": """#,
        ],
    );
    assert_eq!(
        edited(BASE, &edit),
        with(
            BASE,
            &[
                (
                    "\"builder\": { \"agent\": \"general\" }",
                    "\"builder\": { \"agent\": \"general\" },\n    \"worker\": { \"agent\": \"general\" }"
                ),
                (
                    ".output}}?\" }",
                    &format!(".output}}}}?\" }},\n    \"agent-1\": {{ {written} }}")
                ),
                ("[480, 0]", "[480, 0], \"agent-1\": [720, 0]"),
            ]
        )
    );
    let first = members(
        ",\n      ",
        &["\"type\": \"approval\"", "\"message\": \"m\""],
    );
    assert_eq!(
        edited(&new_text("x"), &add("ask", approval("m"), None)),
        format!(
            "{{\n  \"version\": 1,\n  \"name\": \"x\",\n  \"steps\": {{\n    \"ask\": {{\n      {first}\n    }}\n  }}\n}}\n"
        )
    );
}

#[test]
fn add_step_refuses_what_it_cannot_add() {
    let refused = |edit: &Edit| apply(BASE, edit).unwrap_err();
    let taken = refused(&add("test", approval("m"), None));
    assert!(matches!(taken, EditError::Taken(id) if id == "test"));
    let invalid = refused(&add("Not good", approval("m"), None));
    assert!(matches!(invalid, EditError::InvalidId(id) if id == "Not good"));
    for (name, is_taken) in [("builder", true), ("No", false)] {
        let error = refused(&Edit::AddStep {
            id: "new".into(),
            step: approval("m"),
            role: Some((name.into(), role("general"))),
            at: None,
        });
        assert_eq!(matches!(error, EditError::Taken(_)), is_taken);
        assert_eq!(matches!(error, EditError::InvalidId(_)), !is_taken);
    }
}

#[test]
fn delete_step_removes_its_links_and_position() {
    let build = &BASE[BASE.find("    \"build\"").unwrap()..BASE.find("\n    \"review\"").unwrap()];
    assert_eq!(
        edited(BASE, &delete_step("build")),
        with(
            BASE,
            &[
                (build, ""),
                (
                    "    { \"from\": \"build\", \"on\": \"done\", \"to\": \"test\" },\n",
                    ""
                ),
                ("\"build\": [0, 0], ", ""),
            ]
        )
    );
}

#[test]
fn delete_leaves_repeat_and_templates_for_validation() {
    let edited = apply(BASE, &delete_step("build")).unwrap();
    assert!(
        edited
            .text
            .contains(r#""repeat": { "from": "build", "max_attempts": 3 }"#)
    );
    assert!(edited.text.contains("Check {{steps.build.output}}"));
    let issues = validate(&edited.workflow);
    for message in [
        "repeat.from names unknown step `build`",
        "template reads unknown step `build`",
    ] {
        assert!(
            issues
                .iter()
                .any(|i| i.message == message && i.step.as_deref() == Some("review")),
            "{message} not in {issues:?}"
        );
    }
}

#[test]
fn rename_updates_every_reference() {
    assert_eq!(
        edited(BASE, &rename_step("build", "make")),
        with(
            BASE,
            &[
                ("\"build\": {", "\"make\": {"),
                (
                    "Check {{steps.build.output}}",
                    "Check {{steps.make.output}}"
                ),
                ("Keep {{steps.build.output}}", "Keep {{steps.make.output}}"),
                ("\"from\": \"build\", \"max", "\"from\": \"make\", \"max"),
                ("\"from\": \"build\", \"on\"", "\"from\": \"make\", \"on\""),
                ("\"build\": [0, 0]", "\"make\": [0, 0]"),
            ]
        )
    );
    // The target of a link, and a step without a position.
    assert_eq!(
        edited(BASE, &rename_step("ask", "accept")),
        with(
            BASE,
            &[
                ("\"ask\": {", "\"accept\": {"),
                ("\"to\": \"ask\"", "\"to\": \"accept\"")
            ]
        )
    );
}

#[test]
fn rename_leaves_similar_text_alone() {
    let prompt = "build {{steps.build2.output}} {{steps.build}} {{ steps.build.output }} \
                  {{inputs.build}} {{steps.build.output";
    let text = with(
        BASE,
        &[
            ("Check {{steps.build.output}} for {{inputs.goal}}", prompt),
            ("cargo nextest run", "echo build {{steps.build.output}}"),
        ],
    );
    assert_eq!(
        edited(&text, &rename_step("build", "make")),
        with(
            &text,
            &[
                ("\"build\": {", "\"make\": {"),
                ("Keep {{steps.build.output}}", "Keep {{steps.make.output}}"),
                ("\"from\": \"build\", \"max", "\"from\": \"make\", \"max"),
                ("\"from\": \"build\", \"on\"", "\"from\": \"make\", \"on\""),
                ("\"build\": [0, 0]", "\"make\": [0, 0]"),
            ]
        )
    );
}

#[test]
fn rename_from_a_bad_step_id_updates_its_references() {
    // `}}` ends a placeholder, so no reference can name the last of these.
    for (bad, is_named) in [
        ("Build", true),
        ("a b", true),
        ("a{{b", true),
        ("a}}b", false),
    ] {
        let text = BASE
            .replace("\"build\"", &format!("\"{bad}\""))
            .replace("steps.build.", &format!("steps.{bad}."));
        let mut expected = BASE.to_string();
        if !is_named {
            expected = expected.replace("steps.build.", &format!("steps.{bad}."));
        }
        assert_eq!(edited(&text, &rename_step(bad, "build")), expected);
    }
}

#[test]
fn rename_from_a_bad_input_name_updates_its_references() {
    for (bad, is_named) in [
        ("Goal", true),
        ("a b", true),
        ("a{{b", true),
        ("a}}b", false),
    ] {
        let text = BASE
            .replace("\"goal\"", &format!("\"{bad}\""))
            .replace("inputs.goal", &format!("inputs.{bad}"));
        let mut expected = BASE.to_string();
        if !is_named {
            expected = expected.replace("inputs.goal", &format!("inputs.{bad}"));
        }
        let (from, to) = (bad.into(), "goal".into());
        assert_eq!(edited(&text, &Edit::RenameInput { from, to }), expected);
    }
}

#[test]
fn rename_references_changes_exact_references_only() {
    let build = Reference::StepOutput("build".into());
    let make = Reference::StepOutput("make".into());
    for (template, expected) in [
        ("", ""),
        ("{{steps.build.output}}", "{{steps.make.output}}"),
        (
            "\u{e9}{{steps.build.output}}}} {{bad}}{{steps.build.output}}{{",
            "\u{e9}{{steps.make.output}}}} {{bad}}{{steps.make.output}}{{",
        ),
        // Read as one bad placeholder, as `render` reads it.
        ("{{ {{steps.build.output}}", "{{ {{steps.build.output}}"),
        ("{{{steps.build.output}}", "{{{steps.build.output}}"),
        ("{{inputs.build}}", "{{inputs.build}}"),
    ] {
        assert_eq!(rename_references(template, &build, &make), expected);
    }
    let input = |name: &str| Reference::Input(name.into());
    assert_eq!(
        rename_references(
            "{{inputs.a}}{{steps.a.output}}{{inputs.ab}}",
            &input("a"),
            &input("b")
        ),
        "{{inputs.b}}{{steps.a.output}}{{inputs.ab}}"
    );
}

#[test]
fn rename_to_a_used_or_bad_id_is_refused() {
    let text = with(
        BASE,
        &[
            (
                "\"required\": true }",
                "\"required\": true }, \"other\": {}",
            ),
            (
                "\"agent\": \"general\" }",
                "\"agent\": \"general\" }, \"other\": { \"agent\": \"general\" }",
            ),
        ],
    );
    let rename = |kind: usize, from: &str, to: &str| {
        let (from, to) = (from.to_string(), to.to_string());
        match kind {
            0 => Edit::RenameStep { from, to },
            1 => Edit::RenameRole { from, to },
            _ => Edit::RenameInput { from, to },
        }
    };
    for (kind, (from, used)) in [("build", "test"), ("builder", "other"), ("goal", "other")]
        .into_iter()
        .enumerate()
    {
        let refused = |from: &str, to: &str| apply(&text, &rename(kind, from, to)).unwrap_err();
        assert!(matches!(refused(from, used), EditError::Taken(id) if id == used));
        for bad in ["", "Make", "a b", "\u{e9}"] {
            assert!(matches!(refused(from, bad), EditError::InvalidId(id) if id == bad));
        }
        assert!(matches!(refused("ghost", "x"), EditError::Unknown(id) if id == "ghost"));
        assert_eq!(edited(&text, &rename(kind, from, from)), text);
    }
}

#[test]
fn a_left_over_position_is_not_given_to_a_step() {
    // `old` is not a step; only its position is left.
    let text = with(
        BASE,
        &[("\"test\": [240,0]", "\"old\": [9, 9], \"test\": [240,0]")],
    );
    // The renamed step keeps its own position.
    assert_eq!(
        edited(&text, &rename_step("build", "old")),
        edited(BASE, &rename_step("build", "old"))
    );
    // A step without a position stays without one, so its card does not jump.
    assert_eq!(
        edited(&text, &rename_step("ask", "old")),
        edited(BASE, &rename_step("ask", "old"))
    );
    assert_eq!(
        edited(&text, &add("old", approval("m"), None)),
        edited(BASE, &add("old", approval("m"), None))
    );
    assert_eq!(
        apply(&text, &add("old", approval("m"), Some([1.0, 2.0])))
            .unwrap()
            .workflow
            .layout["old"],
        [1.0, 2.0]
    );
    // It was the only position.
    let only = "{\"version\":1,\"name\":\"n\",\"steps\":{\"a\":{\"type\":\"approval\",\"message\":\"\"}},\"layout\":{\"b\":[1,2]}}";
    assert_eq!(
        edited(only, &rename_step("a", "b")),
        "{\"version\":1,\"name\":\"n\",\"steps\":{\"b\":{\"type\":\"approval\",\"message\":\"\"}}}"
    );
    // A refused rename and one to the same id leave it.
    assert!(apply(&text, &rename_step("ghost", "old")).is_err());
    assert_eq!(edited(&text, &rename_step("build", "build")), text);
}

#[test]
fn set_step_changes_only_its_fields() {
    let step = Step::Command {
        run: "true".into(),
        timeout_secs: Some(5),
    };
    let id = "test".into();
    assert_eq!(
        edited(BASE, &Edit::SetStep { id, step }),
        with(
            BASE,
            &[(
                "\"cargo nextest run\", \"type\": \"command\"",
                "\"true\", \"type\": \"command\", \"timeout_secs\": 5"
            )]
        )
    );
}

#[test]
fn check_form_switch_is_one_edit() {
    let set = |role: Option<&str>, prompt: Option<&str>, run: Option<&str>| Edit::SetStep {
        id: "c".into(),
        step: Step::Check {
            role: role.map(Into::into),
            prompt: prompt.map(Into::into),
            run: run.map(Into::into),
            repeat: Some(Repeat {
                from: "a".into(),
                max_attempts: 2,
            }),
            timeout_secs: None,
        },
    };
    let text = |fields: &str| {
        format!(
            "{{\n  \"version\": 1, \"name\": \"n\",\n  \"steps\": {{\n    \"c\": {{ \"type\": \"check\", {fields} }}\n  }}\n}}\n"
        )
    };
    let repeat = r#""repeat": { "from": "a", "max_attempts": 2 }"#;
    let agent = r#""role": "r", "prompt": "p""#;

    let to_command = set(None, None, Some("true"));
    for (before, after) in [
        (
            format!("{agent}, {repeat}"),
            format!("{repeat}, \"run\": \"true\""),
        ),
        (
            format!("{agent}, \"run\": null, {repeat}"),
            format!("\"run\": \"true\", {repeat}"),
        ),
    ] {
        assert_eq!(edited(&text(&before), &to_command), text(&after));
    }

    let to_agent = set(Some("r"), Some("p"), None);
    for (before, after) in [
        (
            format!("\"run\": \"true\", {repeat}"),
            format!(
                "{repeat}, {}",
                members(", ", &["\"role\": \"r\"", "\"prompt\": \"p\""])
            ),
        ),
        (
            format!("\"prompt\": null, \"run\": \"true\", {repeat}"),
            format!("\"prompt\": \"p\", {repeat}, \"role\": \"r\""),
        ),
        (
            format!("\"role\": null, \"prompt\": null, \"run\": \"true\", {repeat}"),
            format!("{agent}, {repeat}"),
        ),
    ] {
        assert_eq!(edited(&text(&before), &to_agent), text(&after));
    }
}

#[test]
fn a_result_that_does_not_parse_is_refused() {
    // The `null` stays in the text, but an approval has no `run`.
    let text = "{\"version\":1,\"name\":\"n\",\"steps\":{\"c\":{\"type\":\"check\",\"run\":null}}}";
    let edit = Edit::SetStep {
        id: "c".into(),
        step: approval("m"),
    };
    assert!(matches!(apply(text, &edit), Err(EditError::Mismatch)));
}

#[test]
fn links_are_added_and_deleted() {
    let new = link("test", Exit::Failed, "ask");
    let added = edited(BASE, &Edit::AddLink(new.clone()));
    let last = "{ \"from\": \"review\", \"on\": \"confirmed\", \"to\": \"ask\" }";
    assert_eq!(
        added,
        with(
            BASE,
            &[(
                last,
                &format!(
                    "{last},\n    {{ \"from\": \"test\", \"on\": \"failed\", \"to\": \"ask\" }}"
                )
            )]
        )
    );
    assert!(matches!(
        apply(&added, &Edit::AddLink(new.clone())),
        Err(EditError::DuplicateLink)
    ));
    assert_eq!(edited(&added, &Edit::DeleteLink(new.clone())), BASE);
    assert!(matches!(
        apply(BASE, &Edit::DeleteLink(new)),
        Err(EditError::Unknown(_))
    ));
    for (from, to) in [("ghost", "ask"), ("test", "ghost")] {
        assert!(matches!(
            apply(BASE, &Edit::AddLink(link(from, Exit::Done, to))),
            Err(EditError::Unknown(id)) if id == "ghost"
        ));
    }
}

#[test]
fn deleting_a_link_that_is_there_twice_leaves_one() {
    let line = "    { \"from\": \"build\", \"on\": \"done\", \"to\": \"test\" },\n";
    let twice = with(BASE, &[(line, &line.repeat(2))]);
    let edit = Edit::DeleteLink(link("build", Exit::Done, "test"));
    assert_eq!(edited(&twice, &edit), BASE);
}

#[test]
fn move_changes_only_layout() {
    assert_eq!(
        edited(
            BASE,
            &move_steps(&[("test", [250.4, 9.5]), ("ask", [-0.4, -3.6])])
        ),
        with(
            BASE,
            &[
                ("[240,0]", "[250,10]"),
                ("[480, 0]", "[480, 0], \"ask\": [0, -4]")
            ]
        )
    );
    // The first move adds `layout`.
    let without = edited(BASE, &Edit::Arrange);
    let all = move_steps(&[("ask", [1.0, 2.0]), ("test", [3.0, 4.0])]);
    assert_eq!(
        edited(&without, &all),
        with(
            &without,
            &[(
                "\n  ]\n",
                "\n  ],\n  \"layout\": {\n    \"ask\": [1, 2],\n    \"test\": [3, 4]\n  }\n"
            )]
        )
    );
}

#[test]
fn a_position_that_cannot_be_stored_is_refused() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for edit in [
            move_steps(&[("build", [1.0, 1.0]), ("test", [0.0, bad])]),
            add("test-2", approval("m"), Some([bad, 0.0])),
        ] {
            let error = apply(BASE, &edit).unwrap_err();
            assert!(matches!(error, EditError::NotFinite(id) if id.starts_with("test")));
        }
    }
    assert!(matches!(
        apply(BASE, &move_steps(&[("ghost", [0.0, 0.0])])),
        Err(EditError::Unknown(id)) if id == "ghost"
    ));
}

#[test]
fn arrange_removes_layout() {
    let layout = &BASE[BASE.find(",\n  \"layout\"").unwrap()..BASE.rfind("\n}").unwrap()];
    assert_eq!(edited(BASE, &Edit::Arrange), with(BASE, &[(layout, "")]));
}

#[test]
fn name_and_description_are_set() {
    assert_eq!(
        edited(BASE, &Edit::SetName("other".into())),
        with(BASE, &[("\"demo\"", "\"other\"")])
    );
    assert!(matches!(
        apply(BASE, &Edit::SetName("Not good".into())),
        Err(EditError::InvalidId(_))
    ));
    let described = edited(BASE, &Edit::SetDescription("Say \"hi\"".into()));
    assert_eq!(
        described,
        with(
            BASE,
            &[(
                "[480, 0] }",
                "[480, 0] },\n  \"description\": \"Say \\\"hi\\\"\""
            )]
        )
    );
    assert_eq!(
        edited(&described, &Edit::SetDescription(String::new())),
        BASE
    );
}

#[test]
fn no_limits_are_written() {
    let text = new_text("x");
    let limits = Limits::default();
    assert_eq!(edited(&text, &Edit::SetLimits(limits)), text);
    for edit in [
        Edit::SetDescription("d".into()),
        add("a", approval("m"), Some([0.0, 0.0])),
    ] {
        assert!(!edited(&text, &edit).contains("limits"));
    }
    // Only the limit that differs from its default.
    let limits = Limits {
        minutes: 5,
        ..limits
    };
    assert_eq!(
        edited(&text, &Edit::SetLimits(limits)),
        with(
            &text,
            &[(
                "\"steps\": {}",
                "\"steps\": {},\n  \"limits\": {\n    \"minutes\": 5\n  }"
            )]
        )
    );
}

#[test]
fn inputs_are_added_replaced_renamed_and_deleted() {
    let set = |name: &str, required, default: Option<&str>| Edit::SetInput {
        name: name.into(),
        input: Input {
            required,
            default: default.map(Into::into),
        },
    };
    let goal = "\"goal\": { \"required\": true }";
    let written = members(", ", &["\"required\": false", "\"default\": \"d\""]);
    assert_eq!(
        edited(BASE, &set("extra", false, Some("d"))),
        with(
            BASE,
            &[(goal, &format!("{goal}, \"extra\": {{ {written} }}"))]
        )
    );
    assert_eq!(
        edited(BASE, &set("goal", false, None)),
        with(BASE, &[("\"required\": true", "\"required\": false")])
    );
    assert!(matches!(
        apply(BASE, &set("Goal", true, None)),
        Err(EditError::InvalidId(_))
    ));

    let (from, to) = ("goal".into(), "aim".into());
    assert_eq!(
        edited(BASE, &Edit::RenameInput { from, to }),
        with(
            BASE,
            &[
                ("\"goal\": {", "\"aim\": {"),
                ("Build {{inputs.goal}}", "Build {{inputs.aim}}"),
                ("for {{inputs.goal}}", "for {{inputs.aim}}"),
            ]
        )
    );
    let delete = |name: &str| Edit::DeleteInput { name: name.into() };
    assert_eq!(
        edited(BASE, &delete("goal")),
        with(BASE, &[(&format!("  \"inputs\": {{ {goal} }},\n"), "")])
    );
    assert!(matches!(
        apply(BASE, &delete("ghost")),
        Err(EditError::Unknown(_))
    ));
}

#[test]
fn roles_are_added_replaced_renamed_and_deleted() {
    let set = |name: &str, model: Option<&str>| Edit::SetRole {
        name: name.into(),
        role: Role {
            agent: "general".into(),
            model: model.map(Into::into),
        },
    };
    let builder = "\"builder\": { \"agent\": \"general\" }";
    assert_eq!(
        edited(BASE, &set("extra", None)),
        with(
            BASE,
            &[(
                builder,
                &format!("{builder},\n    \"extra\": {{ \"agent\": \"general\" }}")
            )]
        )
    );
    assert_eq!(
        edited(BASE, &set("builder", Some("p/m"))),
        with(
            BASE,
            &[(
                builder,
                "\"builder\": { \"agent\": \"general\", \"model\": \"p/m\" }"
            )]
        )
    );
    assert!(matches!(
        apply(BASE, &set("", None)),
        Err(EditError::InvalidId(_))
    ));

    let (from, to) = ("builder".into(), "maker".into());
    assert_eq!(
        edited(BASE, &Edit::RenameRole { from, to }),
        with(
            BASE,
            &[
                ("\"builder\": {", "\"maker\": {"),
                ("\"role\": \"builder\",\n", "\"role\": \"maker\",\n"),
                ("\"role\": \"builder\", ", "\"role\": \"maker\", "),
            ]
        )
    );
    let delete = |name: &str| Edit::DeleteRole { name: name.into() };
    assert_eq!(
        edited(BASE, &delete("builder")),
        with(
            BASE,
            &[(&format!("  \"roles\": {{\n    {builder}\n  }},\n"), "")]
        )
    );
    assert!(matches!(
        apply(BASE, &delete("ghost")),
        Err(EditError::Unknown(_))
    ));
}

#[test]
fn an_edit_that_changes_nothing_returns_the_same_text() {
    let workflow = Workflow::parse(BASE).unwrap();
    for edit in [
        Edit::SetName("demo".into()),
        Edit::SetDescription(String::new()),
        Edit::SetLimits(workflow.limits),
        Edit::SetStep {
            id: "build".into(),
            step: workflow.steps["build"].clone(),
        },
        Edit::SetInput {
            name: "goal".into(),
            input: workflow.inputs["goal"].clone(),
        },
        Edit::SetRole {
            name: "builder".into(),
            role: workflow.roles["builder"].clone(),
        },
        Edit::MoveSteps(BTreeMap::new()),
        move_steps(&[("test", [240.2, 0.0])]),
    ] {
        assert_eq!(edited(BASE, &edit), BASE, "{edit:?}");
    }
}

#[test]
fn unknown_steps_and_bad_texts_are_refused() {
    let step = approval("m");
    let id = "ghost".into();
    for edit in [delete_step("ghost"), Edit::SetStep { id, step }] {
        assert!(matches!(apply(BASE, &edit), Err(EditError::Unknown(id)) if id == "ghost"));
    }
    assert!(matches!(
        apply("{", &Edit::Arrange),
        Err(EditError::Parse(_))
    ));
    // The parser takes the last position; which one to change is not clear.
    let twice = with(
        BASE,
        &[("\"build\": [0, 0]", "\"build\": [0, 0], \"build\": [1, 1]")],
    );
    assert!(matches!(
        apply(&twice, &move_steps(&[("build", [2.0, 2.0])])),
        Err(EditError::Splice(SpliceError::Duplicate(id))) if id == "build"
    ));
    assert_eq!(edited(&twice, &Edit::Arrange), edited(BASE, &Edit::Arrange));
}

#[test]
fn new_text_parses() {
    assert_eq!(
        new_text("x"),
        "{\n  \"version\": 1,\n  \"name\": \"x\",\n  \"steps\": {}\n}\n"
    );
    for name in ["x", "a \"quoted\" \\ name"] {
        let workflow = Workflow::parse(&new_text(name)).unwrap();
        assert_eq!(workflow.name, name);
        assert!(workflow.steps.is_empty());
    }
}

#[test]
fn free_id_takes_the_first_free_number() {
    assert_eq!(free_id("agent", [].into_iter()), "agent-1");
    let used = ["agent-3", "agent-1", "agent", "check-2"];
    assert_eq!(free_id("agent", used.into_iter()), "agent-2");
    assert_eq!(free_id("check", used.into_iter()), "check-1");
}

// ---- Random edits ----

/// The first JSON block after `heading` in a document.
fn json_block(document: &'static str, heading: &str) -> &'static str {
    let (_, after) = document.split_once(heading).unwrap();
    let (_, block) = after.split_once("```json\n").unwrap();
    block.split_once("```").unwrap().0
}

/// Unusual key order, explicit empty members and a left-over position.
const TABS: &str = "{\n\t\"steps\": {\n\t\t\"b\": {\n\t\t\t\"run\": null,\n\t\t\t\"prompt\": \"{{steps.a.output}} {{inputs.i}}\",\n\t\t\t\"role\": \"r\",\n\t\t\t\"type\": \"check\"\n\t\t},\n\n\t\t\"a\": {\"message\": \"m {{bad}} {{steps.b.output}}\", \"type\": \"approval\"}\n\t},\n\t\"layout\": {\"x\": [1.5, -2e1], \"a\": [0, 7]},\n\t\"links\": [],\n\t\"roles\": {\"r\": {\"model\": null, \"agent\": \"general\"}},\n\t\"inputs\": {\"i\": {}},\n\t\"name\": \"tabs\",\n\t\"version\": 1\n}";

const ONE_LINE: &str = r#"{"version":1,"name":"one","limits":{"minutes":9},"inputs":{"i":{"default":""}},"roles":{"r":{"agent":"general"}},"steps":{"a":{"type":"agent","role":"r","prompt":"{{inputs.i}}"},"b":{"type":"check","run":"true","prompt":null,"repeat":{"from":"a","max_attempts":2}}},"links":[{"from":"a","on":"done","to":"b"}]}"#;

/// A small repeatable random number generator (splitmix64).
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn pick(&mut self, of: &[&str]) -> String {
        of[self.below(of.len())].into()
    }

    /// Mostly one of `known`, sometimes a new name or a bad one.
    fn name<'a>(&mut self, known: impl Iterator<Item = &'a String>) -> String {
        let known: Vec<&str> = known.map(String::as_str).collect();
        if known.is_empty() || self.below(3) == 0 {
            self.pick(&["n1", "n2", "n3", "x", "Bad id"])
        } else {
            self.pick(&known)
        }
    }

    fn text(&mut self) -> String {
        self.pick(&[
            "",
            "\"q\" \\ \u{1f600}\n",
            "{{steps.a.output}} {{steps.build.output}}{{inputs.i}}",
            "{{steps.n1.output}} {{inputs.goal}} {{",
        ])
    }

    fn at(&mut self) -> [f64; 2] {
        [(); 2].map(|()| (self.below(200_000) as f64 - 100_000.0) / 7.0)
    }

    fn step(&mut self, workflow: &Workflow, kind: usize) -> Step {
        let timeout_secs = (self.below(2) == 0).then(|| self.below(99) as u64);
        let role = self.name(workflow.roles.keys());
        let is_agent = self.below(2) == 0;
        match kind {
            0 => Step::Agent {
                role,
                prompt: self.text(),
                timeout_secs,
            },
            1 => Step::Command {
                run: self.text(),
                timeout_secs,
            },
            2 => Step::Check {
                role: is_agent.then_some(role),
                prompt: is_agent.then(|| self.text()),
                run: (!is_agent).then(|| self.text()),
                repeat: (self.below(2) == 0).then(|| Repeat {
                    from: self.name(workflow.steps.keys()),
                    max_attempts: 2,
                }),
                timeout_secs,
            },
            _ => approval(&self.text()),
        }
    }

    fn link(&mut self, workflow: &Workflow) -> Link {
        if !workflow.links.is_empty() && self.below(2) == 0 {
            return workflow.links[self.below(workflow.links.len())].clone();
        }
        let from = self.name(workflow.steps.keys());
        let exits = workflow
            .steps
            .get(&from)
            .map_or(&[Exit::Done][..], Step::exits);
        let on = exits[self.below(exits.len())];
        link(&from, on, &self.name(workflow.steps.keys()))
    }

    fn edit(&mut self, w: &Workflow) -> Edit {
        let role = Role {
            agent: self.pick(&["general", "explore"]),
            model: (self.below(2) == 0).then(|| "p/m".into()),
        };
        match self.below(20) {
            0..=2 => {
                let kind = self.below(4);
                Edit::AddStep {
                    id: self.name(w.steps.keys()),
                    step: self.step(w, kind),
                    role: (self.below(3) == 0).then(|| (self.name(w.roles.keys()), role)),
                    at: (self.below(2) == 0).then(|| self.at()),
                }
            }
            3 => delete_step(&self.name(w.steps.keys())),
            4 | 5 => rename_step(&self.name(w.steps.keys()), &self.name(w.layout.keys())),
            6 | 7 => {
                let id = self.name(w.steps.keys());
                // A step keeps its type.
                let kind = match w.steps.get(&id).map(Step::kind) {
                    Some("agent") => 0,
                    Some("command") => 1,
                    Some("check") => 2,
                    _ => 3,
                };
                let step = self.step(w, kind);
                Edit::SetStep { id, step }
            }
            8 | 9 => Edit::AddLink(self.link(w)),
            10 => Edit::DeleteLink(self.link(w)),
            11 => Edit::MoveSteps(
                (0..self.below(4))
                    .map(|_| (self.name(w.steps.keys()), self.at()))
                    .collect(),
            ),
            12 if self.below(3) == 0 => Edit::Arrange,
            12 => Edit::SetName(self.pick(&["one", "two", "Bad name"])),
            13 => Edit::SetDescription(self.text()),
            14 => Edit::SetLimits(Limits {
                minutes: self.below(3) as u32 + 239,
                parallel: self.below(2) as u32 + 4,
                ..w.limits
            }),
            15 => Edit::SetInput {
                name: self.name(w.inputs.keys()),
                input: Input {
                    required: self.below(2) == 0,
                    default: (self.below(2) == 0).then(|| self.text()),
                },
            },
            16 => Edit::RenameInput {
                from: self.name(w.inputs.keys()),
                to: self.name(w.inputs.keys()),
            },
            17 => Edit::RenameRole {
                from: self.name(w.roles.keys()),
                to: self.name(w.roles.keys()),
            },
            18 => Edit::SetRole {
                name: self.name(w.roles.keys()),
                role,
            },
            _ if self.below(2) == 0 => Edit::DeleteInput {
                name: self.name(w.inputs.keys()),
            },
            _ => Edit::DeleteRole {
                name: self.name(w.roles.keys()),
            },
        }
    }
}

#[test]
fn random_edits_keep_the_safety_net() {
    let spec = json_block(include_str!("../../../SPEC.md"), "### 19H.1 ");
    let plan = json_block(
        include_str!("../../../docs/plans/VISUALWORKFLOW.md"),
        "### 5.3 ",
    );
    let crlf = format!("\u{feff}{}", BASE.replace('\n', "\r\n"));
    let files = [spec, plan, &crlf, ONE_LINE, TABS];
    let mut succeeded = 0;
    for seed in 0..100 {
        let mut random = Random(seed);
        let file = files[seed as usize % files.len()];
        let mut text = file.to_string();
        // Ten edits in a row, so that they also meet what others left behind.
        for _ in 0..10 {
            let workflow = Workflow::parse(&text).unwrap();
            let edit = random.edit(&workflow);
            match apply(&text, &edit) {
                Ok(edited) => {
                    let parsed = Workflow::parse(&edited.text).unwrap();
                    assert_eq!(parsed, edited.workflow, "seed {seed} {edit:?}\n{text}");
                    if edited.workflow == workflow {
                        assert_eq!(edited.text, text, "seed {seed} {edit:?}");
                    }
                    succeeded += 1;
                    text = edited.text;
                }
                Err(
                    EditError::Unknown(_)
                    | EditError::Taken(_)
                    | EditError::InvalidId(_)
                    | EditError::DuplicateLink,
                ) => {}
                Err(e) => panic!("seed {seed} {edit:?}: {e}\n{text}"),
            }
        }
        // The file is still laid out as it was.
        assert_eq!(text.starts_with('\u{feff}'), file == crlf);
        let line_ends = text.matches('\n').count();
        let expected = if file == crlf { line_ends } else { 0 };
        assert_eq!(text.matches("\r\n").count(), expected, "{text}");
        assert_eq!(line_ends == 0, file == ONE_LINE, "{text}");
        assert!(file != TABS || !text.contains("\n "), "{text}");
    }
    assert!(succeeded > 500, "only {succeeded} edits succeeded");
}

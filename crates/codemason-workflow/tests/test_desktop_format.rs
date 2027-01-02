//! The file format of a desktop step.

use std::collections::BTreeMap;
use std::sync::Arc;

use codemason_workflow::{
    DryRun, Edit, Exit, MAX_VERSION, Severity, Step, Workflow, apply, needed_version, new_text,
    validate,
};

/// A desktop step `id` with this goal, window and time limit.
fn desktop(id: &str, goal: &str, app: &str, secs: u64) -> String {
    format!(r#""{id}":{{"type":"desktop","goal":"{goal}","app":"{app}","timeout_secs":{secs}}}"#)
}

fn file(version: u32, steps: &str, links: &str) -> String {
    format!(
        r#"{{"version":{version},"name":"w","inputs":{{"x":{{"default":"in"}}}},"steps":{{{steps}}},"links":[{links}]}}"#
    )
}

fn parse(text: &str) -> Workflow {
    Workflow::parse(text).expect("test workflow parses")
}

fn errors_of(workflow: &Workflow) -> Vec<String> {
    let issues = validate(workflow).into_iter();
    issues
        .filter(|issue| issue.severity == Severity::Error)
        .map(|issue| issue.message)
        .collect()
}

/// The errors of a version 3 file with these steps.
fn errors(steps: &str, links: &str) -> Vec<String> {
    errors_of(&parse(&file(3, steps, links)))
}

/// One error, which holds `part`.
#[track_caller]
fn assert_error(errors: &[String], part: &str) {
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(part), "{errors:?}");
}

#[test]
fn a_desktop_step_is_read_and_written_back() {
    let steps = desktop("save", "{{inputs.x}} is saved", "Editor", 60);
    let workflow = parse(&file(3, &steps, ""));
    let step = &workflow.steps["save"];
    assert_eq!(
        *step,
        Step::Desktop {
            goal: "{{inputs.x}} is saved".into(),
            app: "Editor".into(),
            timeout_secs: 60,
        }
    );
    assert_eq!(step.kind(), "desktop");
    let exits = [Exit::Confirmed, Exit::Contradicted, Exit::Uncertain];
    assert_eq!(step.exits(), &exits[..]);
    assert_eq!(errors(&steps, ""), Vec::<String>::new());
    let written = serde_json::to_string(&workflow).expect("written");
    assert_eq!(parse(&written), workflow);
}

#[test]
fn a_desktop_step_must_have_a_time_limit() {
    let without = r#""d":{"type":"desktop","goal":"g","app":"a"}"#;
    let error = Workflow::parse(&file(3, without, "")).expect_err("no time limit");
    assert!(error.to_string().contains("timeout_secs"), "{error}");
    assert_error(
        &errors(&desktop("d", "g", "a", 0), ""),
        "timeout_secs must be at least 1",
    );
}

#[test]
fn an_older_file_with_a_desktop_step_says_how_to_fix_it() {
    assert_eq!(MAX_VERSION, 5);
    for version in [1, 2] {
        let workflow = parse(&file(version, &desktop("d", "g", "a", 9), ""));
        assert_eq!(needed_version(&workflow), 3);
        let errors = errors_of(&workflow);
        assert_error(&errors, "a desktop step needs a newer file format");
        assert_error(&errors, r#"set "version" to 3"#);
    }
}

#[test]
fn the_first_desktop_step_raises_the_version() {
    let step = parse(&file(3, &desktop("d", "g", "a", 9), "")).steps["d"].clone();
    let add = Edit::AddStep {
        id: "d".into(),
        step,
        role: None,
        at: None,
    };
    let added = apply(&new_text("n"), &add).expect("added");
    assert_eq!(parse(&added.text).version, 3);
}

#[test]
fn an_empty_goal_or_window_is_an_error() {
    for empty in ["", "  "] {
        assert_error(&errors(&desktop("d", empty, "a", 9), ""), "goal is empty");
        assert_error(&errors(&desktop("d", "g", empty, 9), ""), "app is empty");
    }
}

#[test]
fn only_the_goal_is_a_template() {
    let first = r#""a":{"type":"command","run":"x"}"#;
    let read = desktop("d", "See {{steps.a.output}}", "Editor", 9);
    let steps = format!("{first},{read}");
    let link = r#"{"from":"a","on":"done","to":"d"}"#;
    assert_eq!(errors(&steps, link), Vec::<String>::new());
    assert_error(&errors(&steps, ""), "neither comes before this step");

    let renamed = Edit::RenameStep {
        from: "a".into(),
        to: "list".into(),
    };
    let after = apply(&file(3, &steps, link), &renamed).expect("renamed");
    assert!(after.text.contains("See {{steps.list.output}}"));

    // The output of a step must not choose which window is acted in.
    let chosen = desktop("d", "g", "{{inputs.x}}", 9);
    assert_error(
        &errors(&chosen, ""),
        "templates (`{{`) are not allowed in app",
    );
}

#[test]
fn a_desktop_step_has_no_exit_done() {
    let steps = format!(
        r#"{},"b":{{"type":"command","run":"x"}}"#,
        desktop("d", "g", "a", 9)
    );
    let link = r#"{"from":"d","on":"done","to":"b"}"#;
    assert_error(&errors(&steps, link), "desktop step `d` has no exit `done`");
}

#[test]
fn the_dry_run_shows_the_goal_and_counts_one_agent() {
    let steps = desktop("d", "{{inputs.x}} is saved", "Editor", 9);
    let run = DryRun::new(Arc::new(parse(&file(3, &steps, ""))));
    assert_eq!(run.agent_starts(), 1);
    let text = run.text("d", &BTreeMap::new()).expect("a good template");
    assert_eq!(text.as_deref(), Some("in is saved"));
}

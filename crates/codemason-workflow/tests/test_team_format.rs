//! The file format of a Team step.

use std::collections::BTreeMap;
use std::sync::Arc;

use codemason_workflow::{
    DryRun, Edit, Exit, MAX_TEAM_AGENTS, Severity, Step, Workflow, apply, needed_version, new_text,
    validate,
};

const COMMAND: &str = r#""a":{"type":"command","run":"x"}"#;

/// A Team step `id` with this blueprint and context, and more `fields`.
fn team(id: &str, blueprint: &str, context: &str, fields: &str) -> String {
    format!(r#""{id}":{{"type":"team","blueprint":"{blueprint}","context":"{context}"{fields}}}"#)
}

fn file(version: u32, limits: &str, steps: &str, links: &str) -> String {
    format!(
        r#"{{"version":{version},"name":"w","inputs":{{"x":{{"default":"in"}}}},"limits":{limits},"steps":{{{steps}}},"links":[{links}]}}"#
    )
}

fn parse(text: &str) -> Workflow {
    Workflow::parse(text).expect("test workflow parses")
}

fn messages(workflow: &Workflow, severity: Severity) -> Vec<String> {
    let issues = validate(workflow).into_iter();
    issues
        .filter(|issue| issue.severity == severity)
        .map(|issue| issue.message)
        .collect()
}

/// The errors of a version 2 file with these steps.
fn errors(steps: &str, links: &str) -> Vec<String> {
    messages(&parse(&file(2, "{}", steps, links)), Severity::Error)
}

/// One error, which holds `part`.
#[track_caller]
fn assert_error(errors: &[String], part: &str) {
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(part), "{errors:?}");
}

#[test]
fn a_team_step_is_read_and_written_back() {
    let more = r#","model":"p/m","timeout_secs":60"#;
    let steps = team("review", "code-review", "Look at {{inputs.x}}", more);
    let workflow = parse(&file(2, "{}", &steps, ""));
    let step = &workflow.steps["review"];
    assert_eq!(
        *step,
        Step::Team {
            blueprint: "code-review".into(),
            context: "Look at {{inputs.x}}".into(),
            model: Some("p/m".into()),
            timeout_secs: Some(60),
        }
    );
    assert_eq!(step.kind(), "team");
    assert_eq!(step.exits(), &[Exit::Done, Exit::Failed][..]);
    assert_eq!(errors(&steps, ""), Vec::<String>::new());
    let written = serde_json::to_string(&workflow).expect("written");
    assert_eq!(parse(&written), workflow);

    let short = parse(&file(2, "{}", &team("t", "b", "c", ""), ""));
    let written = serde_json::to_string(&short.steps["t"]).expect("written");
    assert!(!written.contains("model") && !written.contains("timeout_secs"));
}

#[test]
fn a_version_1_file_with_a_team_says_how_to_fix_it() {
    let workflow = parse(&file(1, "{}", &team("t", "b", "c", ""), ""));
    assert_eq!(needed_version(&workflow), 2);
    let errors = messages(&workflow, Severity::Error);
    assert_error(&errors, r#"set "version" to 2"#);
}

#[test]
fn the_first_team_raises_the_version() {
    let step = parse(&file(2, "{}", &team("t", "b", "c", ""), "")).steps["t"].clone();
    let add = Edit::AddStep {
        id: "t".into(),
        step,
        role: None,
        at: None,
    };
    let added = apply(&new_text("n"), &add).expect("added");
    assert_eq!(parse(&added.text).version, 2);
}

#[test]
fn a_blueprint_is_one_plain_name() {
    for name in ["code-review", "My_team.2"] {
        let errors = errors(&team("t", name, "c", ""), "");
        assert_eq!(errors, Vec::<String>::new(), "{name}");
    }
    let wrong = [
        "",
        " ",
        ".",
        "..",
        "../x",
        "a/b",
        r"a\\b",
        "C:x",
        "{{inputs.x}}",
    ];
    for name in wrong {
        let errors = errors(&team("t", name, "c", ""), "");
        assert_error(&errors, "blueprint must be the name of a team blueprint");
    }
}

#[test]
fn an_empty_context_is_an_error() {
    for context in ["", "  "] {
        assert_error(
            &errors(&team("t", "b", context, ""), ""),
            "context is empty",
        );
    }
}

#[test]
fn a_time_limit_of_0_is_an_error() {
    let steps = team("t", "b", "c", r#","timeout_secs":0"#);
    assert_error(&errors(&steps, ""), "timeout_secs must be at least 1");
}

#[test]
fn context_is_a_template() {
    let read = team("t", "b", "Read {{steps.a.output}}", "");
    let steps = format!("{COMMAND},{read}");
    let link = r#"{"from":"a","on":"done","to":"t"}"#;
    assert_eq!(errors(&steps, link), Vec::<String>::new());
    assert_error(
        &errors(&steps, ""),
        "neither comes before this step nor repeats it",
    );
    assert_error(
        &errors(&team("t", "b", "{{item}}", ""), ""),
        "only for the prompt of a foreach step",
    );

    let renamed = Edit::RenameStep {
        from: "a".into(),
        to: "list".into(),
    };
    let after = apply(&file(2, "{}", &steps, link), &renamed).expect("renamed");
    assert!(after.text.contains("Read {{steps.list.output}}"));
}

#[test]
fn a_team_beside_a_step_that_can_change_files_gives_the_warning() {
    let steps = format!("{COMMAND},{}", team("t", "b", "c", ""));
    let warnings = messages(&parse(&file(2, "{}", &steps, "")), Severity::Warning);
    let expected = "steps `a` and `t` can run in parallel and may both change files";
    assert_eq!(warnings, [expected]);
}

#[test]
fn the_dry_run_has_one_step_and_counts_up_to_9_agents() {
    let steps = team("t", "b", "Look at {{inputs.x}}", "");
    let run = DryRun::new(Arc::new(parse(&file(2, "{}", &steps, ""))));
    assert_eq!(MAX_TEAM_AGENTS, 9);
    assert_eq!(run.agent_starts(), 9);
    let text = run.text("t", &BTreeMap::new()).expect("a good template");
    assert_eq!(text.as_deref(), Some("Look at in"));

    let few = parse(&file(2, r#"{"agent_starts":4}"#, &steps, ""));
    assert_eq!(DryRun::new(Arc::new(few)).agent_starts(), 4);
}

#[test]
fn a_team_counts_as_one_for_parallel() {
    let steps = format!("{COMMAND},{}", team("t", "b", "c", ""));
    let run = DryRun::new(Arc::new(parse(&file(2, r#"{"parallel":2}"#, &steps, ""))));
    let running = ["a", "t"].map(|id| run.step(id));
    assert_eq!(running[0], running[1], "both run: {running:?}");
}

//! Parsing tests for the workflow model.

use codemason_workflow::{Exit, Limits, ParseError, Step, Workflow, validate};

const FIXTURE: &str = include_str!("fixtures/implement-and-review.json");

fn minimal(steps_json: &str) -> String {
    format!(
        r#"{{"version":1,"name":"w","roles":{{"r":{{"agent":"general"}}}},"steps":{steps_json}}}"#
    )
}

#[test]
fn example_parses_and_validates_clean() {
    let wf = Workflow::parse(FIXTURE).expect("fixture parses");
    assert_eq!(wf.steps.len(), 4);
    assert_eq!(wf.links.len(), 4);
    assert_eq!(
        wf.limits,
        Limits {
            agent_starts: 20,
            minutes: 120,
            parallel: 4,
            cost_usd: None,
        }
    );
    assert!(validate(&wf).is_empty(), "{:?}", validate(&wf));
}

#[test]
fn omitted_limits_use_defaults() {
    let wf = Workflow::parse(&minimal(r#"{"a":{"type":"approval","message":"m"}}"#)).unwrap();
    assert_eq!(
        wf.limits,
        Limits {
            agent_starts: 50,
            minutes: 240,
            parallel: 4,
            cost_usd: None,
        }
    );
}

#[test]
fn unknown_field_is_an_error() {
    let text = minimal(r#"{"a":{"type":"command","run":"x","timeout_sec":5}}"#);
    let err = Workflow::parse(&text).unwrap_err();
    assert!(err.to_string().contains("timeout_sec"), "{err}");
}

#[test]
fn version_other_than_1_is_an_error() {
    let text = minimal("{}").replace("\"version\":1", "\"version\":5");
    assert!(matches!(
        Workflow::parse(&text),
        Err(ParseError::UnsupportedVersion(5))
    ));
}

#[test]
fn byte_order_mark_is_accepted() {
    assert!(Workflow::parse(&format!("\u{feff}{FIXTURE}")).is_ok());
}

#[test]
fn duplicate_step_id_is_an_error() {
    let text =
        minimal(r#"{"build":{"type":"command","run":"a"},"build":{"type":"command","run":"b"}}"#);
    let err = Workflow::parse(&text).unwrap_err();
    assert!(err.to_string().contains("build"), "{err}");
}

#[test]
fn duplicate_role_and_input_are_errors() {
    let roles =
        r#"{"version":1,"name":"w","roles":{"r":{"agent":"a"},"r":{"agent":"b"}},"steps":{}}"#;
    let err = Workflow::parse(roles).unwrap_err();
    assert!(err.to_string().contains("duplicate id `r`"), "{err}");
    let inputs = r#"{"version":1,"name":"w","inputs":{"goal":{},"goal":{}},"steps":{}}"#;
    let err = Workflow::parse(inputs).unwrap_err();
    assert!(err.to_string().contains("duplicate id `goal`"), "{err}");
}

#[test]
fn serialized_workflow_parses_back_equal() {
    let wf = Workflow::parse(FIXTURE).unwrap();
    let text = serde_json::to_string(&wf).unwrap();
    assert_eq!(Workflow::parse(&text).unwrap(), wf);
}

#[test]
fn exits_and_step_kinds() {
    for exit in [
        Exit::Done,
        Exit::Failed,
        Exit::Confirmed,
        Exit::Contradicted,
        Exit::Uncertain,
        Exit::Approved,
        Exit::Rejected,
    ] {
        assert_eq!(Exit::parse(exit.as_str()), Some(exit));
    }
    assert_eq!(Exit::parse("nope"), None);
    let approval = Step::Approval {
        message: "m".into(),
    };
    assert_eq!(approval.kind(), "approval");
    assert_eq!(approval.exits(), &[Exit::Approved, Exit::Rejected]);
}

#[test]
fn step_order_is_topological_with_ties_by_id() {
    let wf = Workflow::parse(FIXTURE).unwrap();
    assert_eq!(wf.step_order(), vec!["build", "test", "review", "accept"]);
}

#[test]
fn loop_body_covers_from_to_check() {
    let wf = Workflow::parse(FIXTURE).unwrap();
    let body: Vec<&str> = wf.loop_body("review").into_iter().collect();
    assert_eq!(body, vec!["build", "review", "test"]);
    assert!(wf.loop_body("build").is_empty());
}

//! Tests for what a person and an agent read about a For each step: before the
//! start, in the status of a run, and in the format for the drafting tools.

use codemason_agent::workflow::desk::{FORMAT, FORMAT_EXAMPLE};
use codemason_agent::workflow::render::{cost_limit, cost_text, status, steps};
use codemason_agent::workflow::{DisplayStatus, PartCount, RunReport};
use codemason_storage::{
    TreeCost, WorkflowPartRow, WorkflowPartStatus, WorkflowRunRow, WorkflowRunStatus,
    WorkflowStepRow, WorkflowStepStatus,
};
use codemason_workflow::{Severity, Workflow, validate};
use serde_json::json;

fn workflow(work: &str, cost_usd: Option<f64>) -> Workflow {
    let mut each = json!({
        "type": "foreach", "items": "{{inputs.list}}", "max_items": 40, "parallel": 3,
    });
    if work == "agent" {
        each["role"] = json!("builder");
        each["prompt"] = json!("{{item}}");
    } else {
        each["run"] = json!("cargo test -p \"$CODEMASON_ITEM\"");
    }
    let mut file = json!({
        "version": 2,
        "name": "flow",
        "inputs": { "list": { "required": true } },
        "roles": { "builder": { "agent": "general" } },
        "steps": { "each": each },
        "links": [],
    });
    if let Some(cost_usd) = cost_usd {
        file["limits"] = json!({ "cost_usd": cost_usd });
    }
    Workflow::parse(&file.to_string()).unwrap()
}

fn part(number: u32, item: &str, status: WorkflowPartStatus) -> WorkflowPartRow {
    WorkflowPartRow {
        run_id: "run-1".into(),
        step: "each".into(),
        attempt: 1,
        number,
        item: item.into(),
        status,
        exit: None,
        output: None,
        reason: None,
        session_id: None,
        started_ms: None,
        ended_ms: None,
    }
}

fn ended(number: u32, exit: &str, reason: Option<&str>) -> WorkflowPartRow {
    WorkflowPartRow {
        exit: Some(exit.into()),
        reason: reason.map(Into::into),
        started_ms: Some(0),
        ended_ms: Some(61_000),
        ..part(
            number,
            &format!("\"file-{number}\""),
            WorkflowPartStatus::Finished,
        )
    }
}

fn report(status: DisplayStatus, parts: Vec<WorkflowPartRow>) -> RunReport {
    let source = serde_json::to_string(&workflow("agent", None)).unwrap();
    RunReport {
        run: WorkflowRunRow {
            id: "run-1".into(),
            run_session_id: "session-1".into(),
            name: "flow".into(),
            source,
            inputs_json: "{}".into(),
            blueprints_json: None,
            working_dir: "work".into(),
            starter_session_id: None,
            status: WorkflowRunStatus::Running,
            reason: None,
            owner: None,
            heartbeat_ms: 0,
            active_ms: 0,
            agent_starts: 0,
            cancel_requested: false,
            started_ms: 0,
            ended_ms: None,
            from_job: false,
        },
        status,
        steps: vec![WorkflowStepRow {
            run_id: "run-1".into(),
            step: "each".into(),
            attempt: 1,
            status: WorkflowStepStatus::Running,
            exit: None,
            output: None,
            reason: None,
            session_id: None,
            finish_order: None,
            started_ms: 0,
            ended_ms: None,
        }],
        waiting: Vec::new(),
        cost: TreeCost::default(),
        parts,
    }
}

#[test]
fn the_start_text_shows_the_agent_or_command_and_up_to_40_times_3_at_once() {
    let text = steps(&workflow("agent", None));
    assert!(
        text.contains("agent `general`, up to 40 times, 3 at once"),
        "{text}"
    );
    let text = steps(&workflow("command", None));
    assert!(
        text.contains("command, up to 40 times, 3 at once"),
        "{text}"
    );
    assert!(
        text.contains("    cargo test -p \"$CODEMASON_ITEM\"\n"),
        "{text}"
    );
}

#[test]
fn the_start_text_says_that_cost_is_known_after_a_turn_and_names_models_without_a_price() {
    let unpriced = ["new-model".to_string()];
    assert_eq!(cost_limit(&workflow("agent", None), &unpriced), "");
    let limited = workflow("agent", Some(5.0));
    let text = cost_limit(&limited, &[]);
    assert!(
        text.contains("$5.00") && text.contains("after a turn"),
        "{text}"
    );
    assert!(!text.contains("no known price"), "{text}");
    let text = cost_limit(&limited, &unpriced);
    assert!(
        text.contains("no known price") && text.contains("`new-model`"),
        "{text}"
    );
}

#[test]
fn a_cost_that_is_too_low_says_so() {
    let cost = |usd, unpriced: &[&str]| {
        cost_text(&TreeCost {
            usd,
            unpriced: unpriced.iter().map(|m| (*m).to_string()).collect(),
        })
    };
    assert_eq!(cost(1.2, &[]), "$1.20");
    assert_eq!(cost(0.0, &[]), "$0.00");
    assert_eq!(cost(0.004, &[]), "less than $0.01");
    assert_eq!(cost(1.2, &["a", "b"]), "at least $1.20; no price for a, b");
    assert_eq!(cost(0.004, &["a"]), "at least $0.00; no price for a");
}

#[test]
fn status_shows_the_count_and_the_parts_that_failed_or_run() {
    let mut running = part(3, "\"file-3\"", WorkflowPartStatus::Running);
    running.session_id = Some("s3".into());
    running.started_ms = Some(0);
    let parts = vec![
        ended(1, "done", None),
        ended(2, "failed", Some("exit code 1")),
        running,
        part(4, "\"file-4\"", WorkflowPartStatus::Pending),
    ];
    let mut report = report(DisplayStatus::Running, parts);
    let count = PartCount {
        total: 4,
        done: 1,
        failed: 1,
        running: 1,
    };
    assert_eq!(report.part_count("each", 1), Some(count));
    assert_eq!(report.part_count("each", 2), None);
    assert_eq!(report.part_count("other", 1), None);

    let text = status(&report, "/workflow");
    assert!(
        text.contains("1 of 4 items done, 1 failed, 1 running"),
        "{text}"
    );
    assert!(
        text.contains("  - item 2 `file-2`: failed, 1m1s, `exit code 1`\n"),
        "{text}"
    );
    assert!(text.contains("  - item 3 `file-3`: running, "), "{text}");
    assert!(text.contains("session `s3`"), "{text}");
    assert!(
        !text.contains("file-1") && !text.contains("file-4"),
        "{text}"
    );
    assert!(!text.contains("Cost"), "{text}");

    report.cost.usd = 1.2;
    let text = status(&report, "/workflow");
    assert!(text.contains("Cost so far: `$1.20`.\n"), "{text}");
    // Nobody runs it any more.
    report.status = DisplayStatus::Interrupted;
    let text = status(&report, "/workflow");
    assert!(
        text.contains("1 interrupted") && !text.contains("1 running"),
        "{text}"
    );
    assert!(
        text.contains("item 3 `file-3`: interrupted, session `s3`"),
        "{text}"
    );
}

/// A list can have 500 items, and all can fail.
#[test]
fn status_does_not_list_hundreds_of_items() {
    let parts = (1..=500).map(|n| ended(n, "failed", None)).collect();
    let text = status(&report(DisplayStatus::Failed, parts), "/workflow");
    assert!(text.contains("0 of 500 items done, 500 failed"), "{text}");
    assert_eq!(text.matches("  - item ").count(), 20);
    assert!(text.contains("  - and 480 more\n"), "{text}");
}

#[test]
fn an_item_with_control_characters_is_shown_safely() {
    let mut bad = ended(1, "failed", None);
    bad.item = "\"a\\u001b[31m`b`\\nStep `fake`\"".into();
    let text = status(&report(DisplayStatus::Failed, vec![bad]), "/workflow");
    let is_plain = |c: char| c == '\n' || !c.is_control();
    assert!(text.chars().all(is_plain), "{text:?}");
    let line = text.lines().find(|line| line.contains("item 1")).unwrap();
    assert!(line.contains("fake"), "all on one line: {text}");
}

#[test]
fn the_format_for_agents_describes_foreach_and_cost_usd() {
    for part in [
        "`foreach`",
        "`items`",
        "`max_items`",
        "{{item}}",
        "CODEMASON_ITEM",
        "`cost_usd`",
        "`version`: 1, or 2",
    ] {
        assert!(FORMAT.contains(part), "{part}");
    }
    assert_eq!(Workflow::parse(FORMAT_EXAMPLE).unwrap().version, 1);
    for work in ["agent", "command"] {
        let issues = validate(&workflow(work, Some(5.0)));
        assert!(
            issues.iter().all(|i| i.severity != Severity::Error),
            "{issues:?}"
        );
    }
}

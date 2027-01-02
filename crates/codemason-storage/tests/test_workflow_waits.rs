//! What a workflow run waits for: an approval or the answers to a form.

use chrono::DateTime;
use codemason_storage::{
    NewWorkflowRun, RunOwner, SettleRule, Settled, Storage, WorkflowStepStatus,
};
use codemason_types::{JobSource, RunStanding, RunTrigger, ScheduledRun, WaitKind};

const NOW: i64 = 1_000_000;

/// A workflow with the form `ask-it` and the approval `accept`.
const BOTH: &str = r#"{"steps":{"ask-it":{"type":"ask"},"accept":{"type":"approval"}}}"#;

fn seen(token: &str) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms: NOW,
        stale_before_ms: NOW - 60_000,
    }
}

/// The run `wf` of a job with the workflow `source`, in which `steps` wait.
fn waits(source: &str, steps: &[&str]) -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    let mut job = ScheduledRun::start(
        "first".into(),
        JobSource::Config,
        "job".into(),
        "/work".into(),
        RunTrigger::Schedule,
        "local".into(),
    );
    job.started_at = DateTime::from_timestamp_millis(NOW).unwrap();
    job.workflow = Some("release".into());
    assert!(storage.start_scheduled_run(&job, seen("a")).unwrap());
    let run = NewWorkflowRun {
        id: "wf".into(),
        name: "release".into(),
        source: source.into(),
        inputs_json: "{}".into(),
        blueprints_json: None,
        working_dir: "/work".into(),
        run_session_id: "session-wf".into(),
        starter_session_id: None,
    };
    let linked = storage.insert_job_workflow_run(&run, "w", "first", "a", NOW);
    assert!(linked.unwrap());
    for step in steps {
        let waiting = WorkflowStepStatus::Waiting;
        let started = storage.start_workflow_step("wf", "w", step, waiting, false, NOW);
        assert_eq!(started.unwrap(), Some(1));
    }
    assert!(storage.park_workflow_run("wf", "w", 0).unwrap());
    storage
}

/// The kind of the run, of each of its steps, and of each step to announce.
fn kinds(storage: &Storage) -> (WaitKind, Vec<WaitKind>, Vec<WaitKind>) {
    let runs = storage.waiting_workflow_runs().unwrap();
    let [run] = runs.as_slice() else {
        panic!("not one run: {runs:?}");
    };
    let steps = storage.waiting_job_approvals().unwrap();
    let rule = SettleRule {
        at: seen("b"),
        announce: true,
        ended_before_ms: None,
    };
    let Settled::Open { announce } = storage.settle_job_run("first", &rule).unwrap() else {
        panic!("not open");
    };
    (
        run.kind,
        steps.iter().map(|it| it.step.kind).collect(),
        announce.iter().map(|it| it.kind).collect(),
    )
}

fn standing(storage: &Storage) -> RunStanding {
    storage.run_standing("wf", seen("b")).unwrap().unwrap()
}

#[test]
fn a_waiting_form_is_told_from_an_approval() {
    use WaitKind::{Answer, Approval};
    for (source, step, kind) in [
        (BOTH, "ask-it", Answer),
        (BOTH, "accept", Approval),
        (BOTH, "gone", Approval),
        // Nothing can be read there.
        ("{", "ask-it", Approval),
        ("[]", "ask-it", Approval),
    ] {
        let storage = waits(source, &[step]);
        let expected = (kind, vec![kind], vec![kind]);
        assert_eq!(kinds(&storage), expected, "{source} {step}");
        let expected = match kind {
            Answer => RunStanding::WaitingForAnswer,
            Approval => RunStanding::Waiting,
        };
        assert_eq!(standing(&storage), expected, "{source} {step}");
    }
}

#[test]
fn a_run_with_both_counts_as_waiting_for_approval() {
    use WaitKind::{Answer, Approval};
    let storage = waits(BOTH, &["ask-it", "accept"]);
    let steps = vec![Answer, Approval];
    assert_eq!(kinds(&storage), (Approval, steps.clone(), steps));
    assert_eq!(standing(&storage), RunStanding::Waiting);

    let approve = storage.decide_workflow_step("wf", "accept", None, "approved", "", NOW);
    approve.unwrap();
    assert_eq!(standing(&storage), RunStanding::WaitingForAnswer);
}

#[test]
fn the_state_of_a_form_has_its_own_word() {
    let word = |standing| serde_json::to_string(&standing).unwrap();
    assert_eq!(word(RunStanding::Waiting), r#""waiting""#);
    assert_eq!(
        word(RunStanding::WaitingForAnswer),
        r#""waiting_for_answer""#
    );
}

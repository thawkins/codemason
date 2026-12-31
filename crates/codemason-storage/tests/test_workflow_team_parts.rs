//! What a run keeps for its Team steps: the blueprints, the state of the team, and
//! the count of its agents.

use codemason_storage::{
    AgentStart, NewWorkflowRun, PartState, Storage, WorkflowPartStatus, WorkflowRunStatus,
    WorkflowStepStatus,
};

const START: i64 = 1_000;
const STALE: i64 = 5_000;

/// The live run `r`, owned by `a`, with a running step `team`.
fn with_team(storage: &Storage, blueprints: Option<&str>) {
    let run = NewWorkflowRun {
        id: "r".into(),
        name: "review".into(),
        source: "{}".into(),
        inputs_json: "{}".into(),
        blueprints_json: blueprints.map(str::to_string),
        working_dir: "/work".into(),
        run_session_id: "run-session".into(),
        starter_session_id: None,
    };
    storage.insert_workflow_run(&run, "a", START).unwrap();
    let running = WorkflowStepStatus::Running;
    let attempt = storage.start_workflow_step("r", "a", "team", running, true, START);
    assert_eq!(attempt.unwrap(), Some(1));
}

fn state(number: u32, status: WorkflowPartStatus) -> PartState {
    PartState {
        number,
        item: format!("\"{number}\""),
        status,
        exit: None,
        output: None,
        reason: None,
        session_id: None,
    }
}

fn set(storage: &Storage, owner: &str, parts: &[PartState], now_ms: i64) -> bool {
    storage
        .set_workflow_parts("r", owner, "team", 1, parts, now_ms)
        .unwrap()
}

#[test]
fn the_blueprints_of_a_run_are_kept() {
    let storage = Storage::open_in_memory().unwrap();
    with_team(&storage, Some("{\"b\":1}"));
    let run = storage.workflow_run("r").unwrap().unwrap();
    assert_eq!(run.blueprints_json.as_deref(), Some("{\"b\":1}"));

    let without = Storage::open_in_memory().unwrap();
    with_team(&without, None);
    let run = without.workflow_run("r").unwrap().unwrap();
    assert_eq!(run.blueprints_json, None);
}

#[test]
fn a_part_keeps_its_number_and_its_times() {
    let storage = Storage::open_in_memory().unwrap();
    with_team(&storage, None);
    let (pending, running) = (WorkflowPartStatus::Pending, WorkflowPartStatus::Running);
    let first = [state(1, running), state(2, pending)];
    assert!(set(&storage, "a", &first, START + 1));
    // A second look at the same state changes no time.
    assert!(set(&storage, "a", &first, START + 2));
    let ended = PartState {
        exit: Some("done".into()),
        output: Some("text".into()),
        reason: Some("why".into()),
        session_id: Some("s".into()),
        item: "\"new\"".into(),
        ..state(1, WorkflowPartStatus::Finished)
    };
    // Part 2 is left out, and stays.
    assert!(set(
        &storage,
        "a",
        &[ended.clone(), state(3, running)],
        START + 3
    ));
    assert!(set(&storage, "a", &[ended], START + 4));

    let parts = storage.workflow_part_results("r", "team", 1).unwrap();
    let times: Vec<_> = parts
        .iter()
        .map(|p| (p.number, p.status, p.started_ms, p.ended_ms))
        .collect();
    assert_eq!(
        times,
        [
            (
                1,
                WorkflowPartStatus::Finished,
                Some(START + 1),
                Some(START + 3)
            ),
            (2, pending, None, None),
            (3, running, Some(START + 3), None),
        ]
    );
    let first = &parts[0];
    assert_eq!(first.item, "\"new\"");
    assert_eq!(first.exit.as_deref(), Some("done"));
    assert_eq!(first.output.as_deref(), Some("text"));
    assert_eq!(first.reason.as_deref(), Some("why"));
    assert_eq!(first.session_id.as_deref(), Some("s"));
}

#[test]
fn a_part_that_works_again_has_no_end() {
    let storage = Storage::open_in_memory().unwrap();
    with_team(&storage, None);
    assert!(set(
        &storage,
        "a",
        &[state(1, WorkflowPartStatus::Finished)],
        START + 1
    ));
    assert!(set(
        &storage,
        "a",
        &[state(1, WorkflowPartStatus::Running)],
        START + 2
    ));
    let parts = storage.workflow_parts("r").unwrap();
    assert_eq!(
        (parts[0].started_ms, parts[0].ended_ms),
        (Some(START + 1), None)
    );
}

#[test]
fn another_owner_can_write_nothing() {
    let storage = Storage::open_in_memory().unwrap();
    with_team(&storage, None);
    assert!(!set(
        &storage,
        "b",
        &[state(1, WorkflowPartStatus::Running)],
        START
    ));
    assert!(storage.workflow_parts("r").unwrap().is_empty());
    let start = storage.take_agent_start("r", "b", 50).unwrap();
    assert_eq!(start, AgentStart::NotOwner);
    assert_eq!(storage.workflow_run("r").unwrap().unwrap().agent_starts, 1);
}

#[test]
fn the_last_agent_start_is_given_once() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/storage-agent-start");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("one.db");
    with_team(&Storage::open(&path).unwrap(), None);
    // The step itself took the first of five.
    let takers: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let storage = Storage::open(&path).unwrap();
                let take = || storage.take_agent_start("r", "a", 5).unwrap();
                [take(), take(), take()]
            })
        })
        .collect();
    let got: Vec<AgentStart> = takers
        .into_iter()
        .flat_map(|taker| taker.join().unwrap())
        .collect();
    let count = |of: AgentStart| got.iter().filter(|start| **start == of).count();
    assert_eq!(count(AgentStart::Taken), 4);
    assert_eq!(count(AgentStart::LimitReached), 8);
    let storage = Storage::open(&path).unwrap();
    assert_eq!(storage.workflow_run("r").unwrap().unwrap().agent_starts, 5);
}

#[test]
fn ending_a_run_ends_the_parts_of_its_team() {
    let storage = Storage::open_in_memory().unwrap();
    with_team(&storage, None);
    let parts = [
        state(1, WorkflowPartStatus::Finished),
        state(2, WorkflowPartStatus::Running),
        state(3, WorkflowPartStatus::Pending),
    ];
    assert!(set(&storage, "a", &parts, START));
    let failed = WorkflowRunStatus::Failed;
    let ended = storage.end_workflow_run("r", "a", failed, None, START + 9);
    assert!(ended.unwrap());
    let parts = storage.workflow_parts("r").unwrap().into_iter();
    let states: Vec<_> = parts.map(|p| p.status).collect();
    let cancelled = WorkflowPartStatus::Cancelled;
    assert_eq!(states, [WorkflowPartStatus::Finished, cancelled, cancelled]);
}

#[test]
fn a_database_of_version_36_opens_and_its_run_goes_on() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/storage-team-parts");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.db");
    with_team(&Storage::open(&path).unwrap(), None);
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE workflow_runs DROP COLUMN blueprints_json;
             UPDATE settings SET value = '36' WHERE key = 'schema_version';",
        )
        .unwrap();
    }
    let storage = Storage::open(&path).unwrap();
    let claimed = storage.claim_workflow_run("r", "a", STALE, STALE).unwrap();
    assert!(claimed.is_some());
    let run = storage.workflow_run("r").unwrap().unwrap();
    assert_eq!(run.blueprints_json, None);
    assert!(set(
        &storage,
        "a",
        &[state(1, WorkflowPartStatus::Running)],
        STALE
    ));
}

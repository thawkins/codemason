//! Tests for the parts of a workflow step: the items of a For each step.

use codemason_storage::{
    NewWorkflowRun, SCHEMA_VERSION, Storage, WorkflowPart, WorkflowPartRow, WorkflowPartStatus,
    WorkflowRunStatus, WorkflowStepStatus,
};

const START: i64 = 1_000;
const STALE: i64 = 5_000;

/// The live run `r`, owned by `a`, in `storage`.
fn insert_run(storage: &Storage) {
    let run = NewWorkflowRun {
        id: "r".into(),
        name: "tidy".into(),
        source: "{}".into(),
        inputs_json: "{}".into(),
        blueprints_json: None,
        working_dir: "/work".into(),
        run_session_id: "run-session".into(),
        starter_session_id: None,
    };
    storage.insert_workflow_run(&run, "a", START).unwrap();
}

fn start_step(storage: &Storage, owner: &str) -> u32 {
    let running = WorkflowStepStatus::Running;
    storage
        .start_workflow_step("r", owner, "each", running, false, START)
        .unwrap()
        .unwrap()
}

/// A running step `each` with these items.
fn with_items(items: &[&str]) -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    insert_run(&storage);
    assert_eq!(start_step(&storage, "a"), 1);
    let items: Vec<String> = items.iter().map(|item| format!("\"{item}\"")).collect();
    assert!(
        storage
            .add_workflow_parts("r", "a", "each", 1, &items)
            .unwrap()
    );
    storage
}

fn part(attempt: u32, number: u32) -> WorkflowPart<'static> {
    WorkflowPart {
        run_id: "r",
        step: "each",
        attempt,
        number,
    }
}

fn begin(storage: &Storage, attempt: u32, number: u32) -> bool {
    storage
        .start_workflow_part(&part(attempt, number), "a", true, START + 1)
        .unwrap()
}

fn finish(storage: &Storage, attempt: u32, number: u32, exit: &str) -> bool {
    storage
        .finish_workflow_part(
            &part(attempt, number),
            "a",
            exit,
            "out",
            Some("why"),
            START + 2,
        )
        .unwrap()
}

/// `(attempt, number, status)` of every part.
fn states(storage: &Storage) -> Vec<(u32, u32, WorkflowPartStatus)> {
    let parts = storage.workflow_parts("r").unwrap().into_iter();
    parts.map(|p| (p.attempt, p.number, p.status)).collect()
}

fn agent_starts(storage: &Storage) -> u32 {
    storage.workflow_run("r").unwrap().unwrap().agent_starts
}

#[test]
fn parts_are_kept_in_order_with_their_results() {
    let storage = with_items(&["b", "a"]);
    assert!(begin(&storage, 1, 1));
    assert!(
        storage
            .set_workflow_part_session(&part(1, 1), "a", "s1")
            .unwrap()
    );
    assert!(finish(&storage, 1, 1, "failed"));
    let first = WorkflowPartRow {
        run_id: "r".into(),
        step: "each".into(),
        attempt: 1,
        number: 1,
        item: "\"b\"".into(),
        status: WorkflowPartStatus::Finished,
        exit: Some("failed".into()),
        output: None,
        reason: Some("why".into()),
        session_id: Some("s1".into()),
        started_ms: Some(START + 1),
        ended_ms: Some(START + 2),
    };
    let second = WorkflowPartRow {
        number: 2,
        item: "\"a\"".into(),
        status: WorkflowPartStatus::Pending,
        exit: None,
        reason: None,
        session_id: None,
        started_ms: None,
        ended_ms: None,
        ..first.clone()
    };
    // The list has no outputs: there can be hundreds of long ones.
    assert_eq!(
        storage.workflow_parts("r").unwrap(),
        [first.clone(), second.clone()]
    );
    let whole = WorkflowPartRow {
        output: Some("out".into()),
        ..first
    };
    let results = storage.workflow_part_results("r", "each", 1).unwrap();
    assert_eq!(results, [whole, second]);
    assert_eq!(
        storage.workflow_part_output(&part(1, 1)).unwrap(),
        Some("out".into())
    );
    assert_eq!(storage.workflow_part_output(&part(1, 2)).unwrap(), None);
    assert_eq!(storage.workflow_part_output(&part(1, 9)).unwrap(), None);
}

#[test]
fn another_owner_can_write_nothing() {
    let storage = with_items(&["x", "y"]);
    assert!(begin(&storage, 1, 1));
    let before = storage.workflow_parts("r").unwrap();
    let one = part(1, 1);
    let more = ["1".to_string()];
    assert!(
        !storage
            .add_workflow_parts("r", "b", "each", 2, &more)
            .unwrap()
    );
    assert_eq!(
        storage.adopt_workflow_parts("r", "b", "each", 2).unwrap(),
        None
    );
    assert!(
        !storage
            .start_workflow_part(&part(1, 2), "b", true, START)
            .unwrap()
    );
    assert!(!storage.set_workflow_part_session(&one, "b", "s").unwrap());
    assert!(
        !storage
            .finish_workflow_part(&one, "b", "done", "", None, START)
            .unwrap()
    );
    assert_eq!(storage.workflow_parts("r").unwrap(), before);
    assert_eq!(agent_starts(&storage), 1);
}

#[test]
fn a_part_starts_once_and_ends_once() {
    let storage = with_items(&["x"]);
    assert!(!finish(&storage, 1, 1, "done"), "it has not started");
    assert!(begin(&storage, 1, 1));
    assert!(!begin(&storage, 1, 1));
    assert!(finish(&storage, 1, 1, "done"));
    assert!(!finish(&storage, 1, 1, "failed"));
    assert_eq!(agent_starts(&storage), 1);
}

#[test]
fn only_an_agent_item_counts_as_an_agent_start() {
    let storage = with_items(&["x", "y"]);
    assert!(
        storage
            .start_workflow_part(&part(1, 1), "a", false, START)
            .unwrap()
    );
    assert_eq!(agent_starts(&storage), 0);
    assert!(
        storage
            .start_workflow_part(&part(1, 2), "a", true, START)
            .unwrap()
    );
    assert_eq!(agent_starts(&storage), 1);
}

#[test]
fn a_resume_keeps_finished_and_failed_items_and_frees_the_others() {
    let storage = with_items(&["done", "failed", "running", "pending"]);
    for (number, exit) in [(1, Some("done")), (2, Some("failed")), (3, None)] {
        assert!(begin(&storage, 1, number));
        if let Some(exit) = exit {
            assert!(finish(&storage, 1, number, exit));
        }
    }
    assert!(
        storage
            .set_workflow_part_session(&part(1, 3), "a", "old")
            .unwrap()
    );
    storage
        .claim_workflow_run("r", "a", STALE, STALE)
        .unwrap()
        .expect("claimed");
    assert_eq!(states(&storage)[2], (1, 3, WorkflowPartStatus::Interrupted));

    assert_eq!(start_step(&storage, "a"), 2);
    let adopted = storage.adopt_workflow_parts("r", "a", "each", 2).unwrap();
    let adopted = adopted.expect("the step was interrupted");
    let of = |p: &WorkflowPartRow| (p.number, p.status, p.exit.clone(), p.session_id.clone());
    use WorkflowPartStatus::{Finished, Pending};
    assert_eq!(
        adopted.iter().map(of).collect::<Vec<_>>(),
        [
            (1, Finished, Some("done".into()), None),
            (2, Finished, Some("failed".into()), None),
            (3, Pending, None, None),
            (4, Pending, None, None),
        ]
    );
    assert!(states(&storage).iter().all(|(attempt, ..)| *attempt == 2));
    assert_eq!(
        storage.workflow_part_output(&part(2, 1)).unwrap(),
        Some("out".into())
    );
}

#[test]
fn a_repeated_step_and_a_first_attempt_take_over_nothing() {
    let storage = with_items(&["x"]);
    assert_eq!(
        storage.adopt_workflow_parts("r", "a", "each", 1).unwrap(),
        None
    );
    assert!(begin(&storage, 1, 1) && finish(&storage, 1, 1, "done"));
    storage
        .finish_workflow_step("r", "a", "each", 1, "done", "[]", None, START)
        .unwrap();
    assert_eq!(start_step(&storage, "a"), 2);
    assert_eq!(
        storage.adopt_workflow_parts("r", "a", "each", 2).unwrap(),
        None
    );
    assert_eq!(states(&storage), [(1, 1, WorkflowPartStatus::Finished)]);
}

/// The app is closed, and the run goes on at `now_ms`.
fn interrupt(storage: &Storage, now_ms: i64) {
    let claimed = storage.claim_workflow_run("r", "a", now_ms, now_ms);
    claimed.unwrap().expect("claimed");
}

/// The app was closed again after the resumed step began and before it took the parts over.
#[test]
fn two_interruptions_in_a_row_lose_no_part() {
    let storage = with_items(&["done", "open"]);
    assert!(begin(&storage, 1, 1) && finish(&storage, 1, 1, "done"));
    for attempt in [2, 3] {
        interrupt(&storage, i64::from(attempt) * STALE);
        assert_eq!(start_step(&storage, "a"), attempt);
    }
    let adopted = storage.adopt_workflow_parts("r", "a", "each", 3).unwrap();
    let adopted = adopted.expect("the parts of the first attempt");
    use WorkflowPartStatus::{Finished, Pending};
    let status: Vec<_> = adopted.iter().map(|part| part.status).collect();
    assert_eq!(status, [Finished, Pending]);
    assert!(states(&storage).iter().all(|(attempt, ..)| *attempt == 3));
}

/// An attempt that ended between them had a list of its own, or none.
#[test]
fn parts_from_before_an_attempt_that_ended_are_not_taken_over() {
    let storage = with_items(&["x"]);
    interrupt(&storage, STALE);
    assert_eq!(start_step(&storage, "a"), 2);
    storage
        .finish_workflow_step("r", "a", "each", 2, "failed", "", None, START)
        .unwrap();
    assert_eq!(start_step(&storage, "a"), 3);
    interrupt(&storage, 2 * STALE);
    assert_eq!(start_step(&storage, "a"), 4);
    let adopted = storage.adopt_workflow_parts("r", "a", "each", 4).unwrap();
    assert_eq!(adopted, None);
}

/// The app was closed after the step began and before its list was stored.
#[test]
fn a_step_interrupted_before_its_list_was_stored_has_nothing_to_take_over() {
    let storage = Storage::open_in_memory().unwrap();
    insert_run(&storage);
    start_step(&storage, "a");
    storage.claim_workflow_run("r", "a", STALE, STALE).unwrap();
    assert_eq!(start_step(&storage, "a"), 2);
    assert_eq!(
        storage.adopt_workflow_parts("r", "a", "each", 2).unwrap(),
        None
    );
}

#[test]
fn ending_a_run_ends_its_parts() {
    use WorkflowPartStatus::{Cancelled, Finished};
    for by_cancel in [false, true] {
        let storage = with_items(&["done", "running", "pending"]);
        assert!(begin(&storage, 1, 1) && finish(&storage, 1, 1, "done"));
        assert!(begin(&storage, 1, 2));
        if by_cancel {
            storage.request_workflow_cancel("r", STALE, STALE).unwrap();
        } else {
            let failed = WorkflowRunStatus::Failed;
            assert!(
                storage
                    .end_workflow_run("r", "a", failed, None, STALE)
                    .unwrap()
            );
        }
        assert_eq!(
            states(&storage),
            [(1, 1, Finished), (1, 2, Cancelled), (1, 3, Cancelled)]
        );
        assert!(
            !finish(&storage, 1, 2, "done"),
            "a late result is not stored"
        );
    }
}

#[test]
fn a_database_of_the_version_before_opens_and_its_run_goes_on() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/storage-workflow-parts");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.db");
    {
        let storage = Storage::open(&path).unwrap();
        insert_run(&storage);
        start_step(&storage, "a");
    }
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "DROP TABLE workflow_step_parts;
             ALTER TABLE run_cost_summaries DROP COLUMN unpriced_model;
             UPDATE settings SET value = '35' WHERE key = 'schema_version';",
        )
        .unwrap();
    }
    const { assert!(SCHEMA_VERSION > 35) };
    let storage = Storage::open(&path).unwrap();
    storage
        .claim_workflow_run("r", "a", STALE, STALE)
        .unwrap()
        .expect("claimed");
    assert_eq!(start_step(&storage, "a"), 2);
    assert!(
        storage
            .add_workflow_parts("r", "a", "each", 2, &["1".into()])
            .unwrap()
    );
    assert_eq!(states(&storage), [(2, 1, WorkflowPartStatus::Pending)]);
    assert!(storage.list_run_cost_summaries("s").unwrap().is_empty());
}

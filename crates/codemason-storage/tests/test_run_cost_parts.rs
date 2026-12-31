//! What each turn cost, by provider, model and purpose: the parts of a turn,
//! the turns stored before there were parts, and the sums over both.

use codemason_storage::storage::{
    RunCostSummaryRow, SCHEMA_VERSION, SessionKind, Storage, StoredCostPart,
};
use codemason_types::cost::{CostDetail, CostPart, CostPurpose, CostState};

/// Takes away what version 37 added.
const REWIND_TO_36: &str = "DROP TABLE run_cost_parts;
    ALTER TABLE run_cost_summaries DROP COLUMN state;
    ALTER TABLE run_cost_summaries DROP COLUMN requests;
    ALTER TABLE run_cost_summaries DROP COLUMN cache_read_tokens;
    ALTER TABLE run_cost_summaries DROP COLUMN cache_write_tokens;
    UPDATE settings SET value = '36' WHERE key = 'schema_version';";

/// The insert of version 36, for a turn that used no model without a price.
const OLD_INSERT: &str = "INSERT INTO run_cost_summaries (id, session_id, model_id, input_tokens,
    output_tokens, total_cost_usd, duration_ms, created_at, unpriced_model)
    VALUES (?1, 's', 'm1', 100, 10, ?2, 1000, ?3, NULL)";

/// The insert of version 36, for a turn that also used the model `new`, which has
/// no price.
const OLD_INSERT_NAMING: &str = "INSERT INTO run_cost_summaries (id, session_id, model_id,
    input_tokens, output_tokens, total_cost_usd, duration_ms, created_at, unpriced_model)
    VALUES (?1, 's', 'm1', 100, 10, ?2, 1000, ?3, 'new')";

const T1: &str = "2026-12-01T10:00:00+00:00";
const T2: &str = "2026-12-02T10:00:00+00:00";

fn turn(id: &str, session: &str, created_at: &str) -> RunCostSummaryRow {
    RunCostSummaryRow {
        id: id.to_string(),
        session_id: session.to_string(),
        model_id: "m1".to_string(),
        input_tokens: 1_300,
        output_tokens: 130,
        total_cost_usd: 0.75,
        duration_ms: 5_000,
        created_at: created_at.to_string(),
        detail: CostDetail {
            run_id: id.to_string(),
            state: CostState::Partial,
            requests: 5,
            cache_read_tokens: 700,
            cache_write_tokens: 70,
        },
    }
}

fn part(model: &str, purpose: CostPurpose, cost_usd: f64, state: CostState) -> CostPart {
    CostPart {
        provider_id: "ollama_cloud".to_string(),
        model_id: model.to_string(),
        purpose,
        requests: 2,
        input_tokens: 400,
        output_tokens: 40,
        cache_read_tokens: 300,
        cache_write_tokens: 30,
        cost_usd,
        state,
    }
}

fn chat(model: &str, cost_usd: f64) -> CostPart {
    part(model, CostPurpose::Chat, cost_usd, CostState::Estimated)
}

fn with_session() -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("s", "/tmp/p").unwrap();
    storage
}

fn count(storage: &Storage, table: &str) -> i64 {
    let conn = storage.conn_lock_for_test().unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn models(parts: &[StoredCostPart]) -> Vec<&str> {
    parts.iter().map(|p| p.part.model_id.as_str()).collect()
}

#[test]
fn migration_keeps_old_rows() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage.create_session("s", "/tmp/p").unwrap();
    drop(storage);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(REWIND_TO_36).unwrap();
    old.execute(OLD_INSERT, rusqlite::params!["priced", 0.5, T1])
        .unwrap();
    old.execute(OLD_INSERT, rusqlite::params!["zero", 0.0, T2])
        .unwrap();
    drop(old);

    let read = || {
        let storage = Storage::open(&path).unwrap();
        let rows = storage.list_run_cost_summaries("s").unwrap();
        let conn = storage.conn_lock_for_test().unwrap();
        let stored: Vec<(String, String)> = conn
            .prepare("SELECT id, state FROM run_cost_summaries ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let schema: i64 = conn
            .query_row(
                "SELECT schema_version FROM pragma_schema_version",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let version: String = conn
            .query_row(
                "SELECT value || updated_at FROM settings WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        (
            serde_json::to_string(&rows).unwrap(),
            stored,
            schema,
            version,
            rows,
        )
    };
    let first = read();
    let rows = &first.4;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].detail.state, CostState::Estimated);
    assert_eq!(rows[0].detail.run_id, "priced");
    assert!((rows[0].total_cost_usd - 0.5).abs() < 1e-12);
    assert_eq!(rows[1].detail.state, CostState::Unknown);
    assert_eq!(rows[1].detail.requests, 0);
    assert_eq!(
        first.1,
        [
            ("priced".to_string(), "estimated".to_string()),
            ("zero".to_string(), "unknown".to_string())
        ]
    );
    assert!(first.3.starts_with(&SCHEMA_VERSION.to_string()));

    let second = read();
    assert_eq!(
        (first.0, first.1, first.2, first.3),
        (second.0, second.1, second.2, second.3)
    );
}

/// An older build sets the version back, so the migration runs again on a
/// database that has everything.
#[test]
fn migration_runs_again_after_an_older_build() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage.create_session("s", "/tmp/p").unwrap();
    let mut free = turn("free", "s", T1);
    free.total_cost_usd = 0.0;
    free.detail.state = CostState::Free;
    storage
        .create_run_cost(
            &free,
            &[part("m1", CostPurpose::Chat, 0.0, CostState::Free)],
        )
        .unwrap();
    drop(storage);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch("UPDATE settings SET value = '36' WHERE key = 'schema_version';")
        .unwrap();
    old.execute(OLD_INSERT, rusqlite::params!["priced", 0.5, T2])
        .unwrap();
    old.execute(OLD_INSERT, rusqlite::params!["zero", 0.0, T2])
        .unwrap();
    drop(old);

    let storage = Storage::open(&path).unwrap();
    let states: Vec<_> = storage
        .session_cost_parts("s")
        .unwrap()
        .into_iter()
        .map(|p| (p.run_id.unwrap(), p.part.state))
        .collect();
    assert_eq!(states.len(), 3);
    for expected in [
        ("free".to_string(), CostState::Free),
        ("priced".to_string(), CostState::Estimated),
        ("zero".to_string(), CostState::Unknown),
    ] {
        assert!(states.contains(&expected), "{expected:?} in {states:?}");
    }
    let rows = storage.list_run_cost_summaries("s").unwrap();
    let state = |id: &str| rows.iter().find(|r| r.id == id).unwrap().detail.state;
    assert_eq!(state("priced"), CostState::Estimated);
    assert_eq!(state("zero"), CostState::Unknown);
}

/// What version 36 stored for workflows stays: the items of a step, and the model
/// without a price, which makes the cost of its turn a lower limit.
#[test]
fn migration_from_36_keeps_what_workflows_stored() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage.create_session("s", "/tmp/p").unwrap();
    drop(storage);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(REWIND_TO_36).unwrap();
    old.execute_batch(
        "INSERT INTO workflow_step_parts (run_id, step, attempt, number, item, status)
         VALUES ('r', 'each', 1, 1, '\"a\"', 'finished');",
    )
    .unwrap();
    old.execute(OLD_INSERT, rusqlite::params!["local", 0.0, T1])
        .unwrap();
    for (id, usd) in [("mixed", 0.5), ("none", 0.0)] {
        old.execute(OLD_INSERT_NAMING, rusqlite::params![id, usd, T2])
            .unwrap();
    }
    drop(old);

    let storage = Storage::open(&path).unwrap();
    assert_eq!(count(&storage, "workflow_step_parts"), 1);
    let rows = storage.list_run_cost_summaries("s").unwrap();
    let state = |id: &str| rows.iter().find(|r| r.id == id).unwrap().detail.state;
    assert_eq!(state("mixed"), CostState::Partial);
    assert_eq!(state("none"), CostState::Unknown);

    // What the run goes on to cost is added to it.
    let new = [
        chat("m1", 0.25),
        part("newer", CostPurpose::Chat, 0.0, CostState::Unknown),
    ];
    storage.create_run_cost(&turn("r", "s", T2), &new).unwrap();
    let cost = storage.session_tree_cost("s").unwrap();
    assert!((cost.usd - 0.75).abs() < 1e-12, "{cost:?}");
    assert_eq!(cost.unpriced, ["new", "newer"]);
}

/// Before the merge the parts were version 36, without what `main` added in 36.
#[test]
fn a_database_of_the_branch_gets_what_36_added() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage.create_session("s", "/tmp/p").unwrap();
    storage
        .create_run_cost(&turn("r", "s", T1), &[chat("m1", 0.75)])
        .unwrap();
    drop(storage);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "DROP TABLE workflow_step_parts;
         ALTER TABLE run_cost_summaries DROP COLUMN unpriced_model;
         UPDATE settings SET value = '36' WHERE key = 'schema_version';",
    )
    .unwrap();
    drop(old);

    let storage = Storage::open(&path).unwrap();
    assert_eq!(count(&storage, "workflow_step_parts"), 0);
    let cost = storage.session_tree_cost("s").unwrap();
    assert!((cost.usd - 0.75).abs() < 1e-12, "{cost:?}");
    assert_eq!(cost.unpriced, Vec::<String>::new());
}

/// An older build knows nothing of the parts when it deletes a session.
#[test]
fn older_build_can_delete_a_session_with_parts() {
    let storage = with_session();
    storage.create_cost_parts("s", &[chat("m1", 0.1)]).unwrap();
    storage
        .conn_lock_for_test()
        .unwrap()
        .execute("DELETE FROM sessions WHERE id = 's'", [])
        .unwrap();
    assert_eq!(count(&storage, "run_cost_parts"), 0);
}

#[test]
fn turn_and_parts_come_back_as_written() {
    let storage = with_session();
    let parts = [
        chat("m1", 0.75),
        part("m1", CostPurpose::GoalCheck, 0.0, CostState::Unknown),
        part("m2", CostPurpose::Compaction, 0.0, CostState::NotBilled),
        part("m3", CostPurpose::SecurityCheck, 0.0, CostState::Free),
        part("m4", CostPurpose::Chat, 0.2, CostState::Actual),
        part("m5", CostPurpose::Chat, 0.2, CostState::Partial),
    ];
    let row = turn("r", "s", T1);
    storage.create_run_cost(&row, &parts).unwrap();

    let stored = storage.session_cost_parts("s").unwrap();
    assert!(stored.iter().all(|p| p.run_id.as_deref() == Some("r")));
    let read: Vec<CostPart> = stored.into_iter().map(|p| p.part).collect();
    assert_eq!(read, parts);
    let rows = storage.list_run_cost_summaries("s").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].detail, row.detail);
}

#[test]
fn turn_and_parts_are_one_write() {
    let storage = with_session();
    let parts = [chat("m1", 0.1)];
    assert!(
        storage
            .create_run_cost(&turn("r", "nowhere", T1), &parts)
            .is_err()
    );
    assert_eq!(count(&storage, "run_cost_parts"), 0);
    assert_eq!(count(&storage, "run_cost_summaries"), 0);
    assert!(storage.create_cost_parts("nowhere", &parts).is_err());
    assert_eq!(count(&storage, "run_cost_parts"), 0);

    // A part that cannot be stored takes its turn with it: NaN is stored as NULL.
    let broken = [chat("m1", 0.1), chat("m1", f64::NAN)];
    assert!(
        storage
            .create_run_cost(&turn("r", "s", T1), &broken)
            .is_err()
    );
    assert_eq!(count(&storage, "run_cost_parts"), 0);
    assert_eq!(count(&storage, "run_cost_summaries"), 0);
}

#[test]
fn old_rows_count_as_a_part() {
    let storage = with_session();
    storage
        .create_run_cost_summary(&turn("old", "s", T1))
        .unwrap();
    storage
        .create_run_cost(&turn("new", "s", T2), &[chat("m2", 0.1)])
        .unwrap();

    let parts = storage.session_cost_parts("s").unwrap();
    assert_eq!(models(&parts), ["m1", "m2"]);
    assert_eq!(
        parts[0],
        StoredCostPart {
            run_id: Some("old".to_string()),
            part: CostPart {
                provider_id: String::new(),
                model_id: "m1".to_string(),
                purpose: CostPurpose::Chat,
                requests: 5,
                input_tokens: 1_300,
                output_tokens: 130,
                cache_read_tokens: 700,
                cache_write_tokens: 70,
                cost_usd: 0.75,
                state: CostState::Partial,
            },
        }
    );
}

#[test]
fn unknown_names_are_read_not_refused() {
    let storage = with_session();
    storage
        .create_run_cost(&turn("r", "s", T1), &[chat("m1", 0.1)])
        .unwrap();
    storage
        .conn_lock_for_test()
        .unwrap()
        .execute_batch(
            "UPDATE run_cost_parts SET state = 'later', purpose = 'later';
             UPDATE run_cost_summaries SET state = 'later';",
        )
        .unwrap();
    let parts = storage.session_cost_parts("s").unwrap();
    assert_eq!(parts[0].part.state, CostState::Unknown);
    assert_eq!(parts[0].part.purpose, CostPurpose::Chat);
    let rows = storage.list_run_cost_summaries("s").unwrap();
    assert_eq!(rows[0].detail.state, CostState::Unknown);
    let stats = storage.usage_stats(None, None).unwrap();
    assert_eq!(stats[0].state, CostState::Unknown);
}

#[test]
fn stats_split_a_turn_by_model() {
    let storage = with_session();
    let mut compaction = part("m2", CostPurpose::Compaction, 0.05, CostState::Actual);
    compaction.input_tokens = 900;
    compaction.output_tokens = 90;
    compaction.cache_read_tokens = 0;
    let parts = [
        compaction,
        chat("m1", 0.6),
        part("m1", CostPurpose::GoalCheck, 0.0, CostState::Unknown),
    ];
    storage
        .create_run_cost(&turn("r", "s", T1), &parts)
        .unwrap();

    let stats = storage.usage_stats(None, None).unwrap();
    assert_eq!(stats.len(), 2);
    let (m1, m2) = (&stats[0], &stats[1]);
    assert_eq!((m1.model_id.as_str(), m2.model_id.as_str()), ("m1", "m2"));
    assert_eq!((m1.runs, m2.runs), (1, 1));
    assert_eq!((m1.sessions, m2.sessions), (1, 1));
    assert_eq!((m1.input_tokens, m2.input_tokens), (800, 900));
    assert_eq!((m1.output_tokens, m2.output_tokens), (80, 90));
    assert_eq!((m1.cache_read_tokens, m2.cache_read_tokens), (600, 0));
    assert!((m1.total_cost_usd - 0.6).abs() < 1e-12);
    assert!((m2.total_cost_usd - 0.05).abs() < 1e-12);
    assert_eq!(
        (m1.state, m2.state),
        (CostState::Partial, CostState::Actual)
    );
    assert_eq!((m1.duration_ms, m2.duration_ms), (5_000, 0));
    // The turn is one run, whatever the number of its models.
    assert_eq!(storage.usage_run_count(None, None).unwrap(), 1);
}

/// The time of a turn whose own model did not answer is not lost.
#[test]
fn stats_keep_the_time_of_a_turn_answered_by_another_model() {
    let storage = with_session();
    storage
        .create_run_cost(&turn("r", "s", T1), &[chat("m2", 0.1), chat("m3", 0.2)])
        .unwrap();
    let stats = storage.usage_stats(None, None).unwrap();
    let time: Vec<_> = stats
        .iter()
        .map(|r| (r.model_id.as_str(), r.duration_ms))
        .collect();
    assert_eq!(time, [("m3", 0), ("m2", 5_000)]);
}

#[test]
fn manual_compaction_is_not_a_run() {
    let storage = with_session();
    let compaction = part("m1", CostPurpose::Compaction, 0.25, CostState::Estimated);
    storage
        .create_cost_parts("s", std::slice::from_ref(&compaction))
        .unwrap();

    let parts = storage.session_cost_parts("s").unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].run_id, None);
    assert_eq!(parts[0].part, compaction);
    let stats = storage.usage_stats(None, None).unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!((stats[0].runs, stats[0].sessions), (0, 1));
    assert!((stats[0].total_cost_usd - 0.25).abs() < 1e-12);
    assert_eq!(storage.usage_run_count(None, None).unwrap(), 0);
    assert_eq!(storage.usage_session_count(None, None).unwrap(), 1);
}

#[test]
fn subagents_are_found_at_any_depth() {
    let storage = with_session();
    for (id, parent) in [("child", "s"), ("grandchild", "child")] {
        storage
            .create_session_with(id, "/tmp/p", Some(parent), SessionKind::Subagent)
            .unwrap();
    }
    storage.create_session("sibling", "/tmp/p").unwrap();
    for (session, model, at) in [
        ("s", "own", T2),
        ("child", "child-old", T1),
        ("child", "child-new", T2),
        ("grandchild", "grandchild", T2),
        ("sibling", "sibling", T2),
    ] {
        storage
            .create_run_cost(&turn(model, session, at), &[chat(model, 0.1)])
            .unwrap();
    }
    let all = storage.subagent_cost_parts("s", None).unwrap();
    assert_eq!(models(&all), ["child-old", "child-new", "grandchild"]);
    let new = storage.subagent_cost_parts("s", Some(T2)).unwrap();
    assert_eq!(models(&new), ["child-new", "grandchild"]);
    assert_eq!(storage.subagent_cost_parts("sibling", None).unwrap(), []);
}

#[test]
fn deleting_a_session_deletes_its_parts() {
    let storage = with_session();
    storage.create_session("other", "/tmp/p").unwrap();
    storage
        .create_run_cost(&turn("r", "s", T1), &[chat("m1", 0.1)])
        .unwrap();
    storage.create_cost_parts("s", &[chat("m1", 0.1)]).unwrap();
    storage
        .create_cost_parts("other", &[chat("m1", 0.1)])
        .unwrap();
    storage.delete_session("s").unwrap();
    assert_eq!(count(&storage, "run_cost_parts"), 1);
    assert_eq!(storage.session_cost_parts("other").unwrap().len(), 1);
}

#[test]
fn json_without_detail_follows_the_rule_of_old_rows() {
    let read = |cost: &str| -> RunCostSummaryRow {
        serde_json::from_str(&format!(
            r#"{{"id":"r","session_id":"s","model_id":"m","input_tokens":1,"output_tokens":2,
                "total_cost_usd":{cost},"duration_ms":3,"created_at":"{T1}"}}"#
        ))
        .unwrap()
    };
    assert_eq!(read("0.5").detail.state, CostState::Estimated);
    assert_eq!(read("0.0").detail.state, CostState::Unknown);
    assert_eq!(read("0.0").detail.run_id, "r");

    let row = turn("r", "s", T1);
    let back: RunCostSummaryRow =
        serde_json::from_str(&serde_json::to_string(&row).unwrap()).unwrap();
    assert_eq!(back.detail, row.detail);
}

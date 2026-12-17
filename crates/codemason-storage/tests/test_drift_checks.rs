//! Storage for drift checks (spec `driftwatch`, FR-010, FR-012, FR-013).
//!
//! Covers the round trip, ordering, labelling, the session-delete cascade and
//! the version-23 upgrade. The fixture for the upgrade lives under the
//! git-ignored `target/temp/` tree.

use std::path::{Path, PathBuf};

use codemason_storage::{NewDriftCheck, SCHEMA_VERSION, Storage};

/// The `schema_version` of the release before `drift_checks`. Frozen.
const PRE_DRIFT_CHECKS_VERSION: &str = "23";

/// A successful check for `session` at `step`.
fn ok_check(session: &str, step: i64) -> NewDriftCheck {
    NewDriftCheck {
        session_id: session.to_string(),
        step,
        model: "m1".to_string(),
        state: format!("state {step}"),
        questions: "[\"q\"]".to_string(),
        answers: Some("[\"a\"]".to_string()),
        drift_score: Some(0.25),
        latency_ms: 40,
        error: None,
    }
}

/// A failed check for `session` at `step`.
fn failed_check(session: &str, step: i64) -> NewDriftCheck {
    NewDriftCheck {
        answers: None,
        drift_score: None,
        error: Some("connection refused".to_string()),
        ..ok_check(session, step)
    }
}

/// An in-memory database holding the sessions `s1` and `s2`.
fn open_with_sessions() -> Storage {
    let storage = Storage::open_in_memory().expect("open");
    for id in ["s1", "s2"] {
        storage.create_session(id, "/work").expect("session");
    }
    storage
}

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/drift_checks")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

#[test]
fn test_a_check_round_trips() {
    let storage = open_with_sessions();
    let check = ok_check("s1", 3);
    let id = storage.add_drift_check(&check).expect("add");
    let rows = storage.recent_drift_checks("s1", 10).expect("recent");
    assert_eq!(rows.len(), 1);
    assert_eq!(Some(rows[0].id), id);
    assert_eq!(rows[0].check, check);
    assert_eq!(rows[0].label, None);
    assert!(!rows[0].created_at.is_empty(), "the time is recorded");

    let failed = failed_check("s1", 4);
    storage.add_drift_check(&failed).expect("add failed");
    let rows = storage.recent_drift_checks("s1", 10).expect("recent");
    assert_eq!(rows[0].check, failed);
}

#[test]
fn test_recent_checks_are_newest_first_and_limited() {
    let storage = open_with_sessions();
    for step in 1..=4 {
        storage.add_drift_check(&ok_check("s1", step)).expect("add");
    }
    storage.add_drift_check(&ok_check("s2", 9)).expect("add");
    let steps: Vec<i64> = storage
        .recent_drift_checks("s1", 3)
        .expect("recent")
        .iter()
        .map(|r| r.check.step)
        .collect();
    assert_eq!(steps, vec![4, 3, 2]);
}

#[test]
fn test_label_skips_a_newer_failed_check_and_replaces_a_label() {
    let storage = open_with_sessions();
    storage.add_drift_check(&ok_check("s1", 1)).expect("add");
    storage
        .add_drift_check(&failed_check("s1", 2))
        .expect("add");

    assert!(
        storage
            .label_latest_drift_check("s1", "drifting")
            .expect("label")
    );
    let rows = storage.recent_drift_checks("s1", 10).expect("recent");
    assert_eq!(
        rows[0].label, None,
        "the newer failed check stays unlabelled"
    );
    assert_eq!(rows[1].label.as_deref(), Some("drifting"));

    assert!(
        storage
            .label_latest_drift_check("s1", "on_track")
            .expect("relabel")
    );
    let rows = storage.recent_drift_checks("s1", 10).expect("recent");
    assert_eq!(rows[1].label.as_deref(), Some("on_track"));
}

#[test]
fn test_label_returns_false_without_a_successful_check() {
    let storage = open_with_sessions();
    assert!(!storage.label_latest_drift_check("s1", "x").expect("empty"));
    storage
        .add_drift_check(&failed_check("s1", 1))
        .expect("add");
    storage.add_drift_check(&ok_check("s2", 1)).expect("add");
    assert!(
        !storage
            .label_latest_drift_check("s1", "x")
            .expect("failed only")
    );
    let rows = storage.recent_drift_checks("s2", 10).expect("recent");
    assert_eq!(rows[0].label, None, "another session's check is untouched");
}

#[test]
fn test_counts_and_labelled_checks_cover_all_sessions() {
    let storage = open_with_sessions();
    let zero = storage.drift_check_counts().expect("counts");
    assert_eq!((zero.total, zero.failed, zero.labelled), (0, 0, 0));

    storage.add_drift_check(&ok_check("s1", 1)).expect("add");
    storage
        .add_drift_check(&failed_check("s1", 2))
        .expect("add");
    storage.add_drift_check(&ok_check("s2", 1)).expect("add");
    assert!(storage.label_latest_drift_check("s1", "a").expect("label"));
    assert!(storage.label_latest_drift_check("s2", "b").expect("label"));

    let counts = storage.drift_check_counts().expect("counts");
    assert_eq!((counts.total, counts.failed, counts.labelled), (3, 1, 2));
    let labelled = storage.labelled_drift_checks().expect("labelled");
    let labels: Vec<_> = labelled.iter().map(|r| r.label.as_deref()).collect();
    assert_eq!(labels, vec![Some("a"), Some("b")], "oldest first");
}

#[test]
fn test_delete_session_removes_only_its_checks() {
    let storage = open_with_sessions();
    storage.add_drift_check(&ok_check("s1", 1)).expect("add");
    storage.add_drift_check(&ok_check("s2", 1)).expect("add");
    storage.delete_session("s1").expect("delete");
    assert!(
        storage
            .recent_drift_checks("s1", 10)
            .expect("s1")
            .is_empty(),
        "the deleted session keeps no checks"
    );
    assert_eq!(storage.recent_drift_checks("s2", 10).expect("s2").len(), 1);
}

#[test]
fn test_a_check_for_a_missing_session_is_not_stored() {
    let storage = open_with_sessions();
    storage.delete_session("s1").expect("delete");

    let deleted = storage.add_drift_check(&ok_check("s1", 1)).expect("add");
    let unknown = storage
        .add_drift_check(&failed_check("never", 1))
        .expect("add");

    assert_eq!((deleted, unknown), (None, None));
    assert_eq!(storage.drift_check_counts().expect("counts").total, 0);
}

#[test]
fn test_table_is_created_on_a_version_23_database() {
    let path = db_path("upgrade");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "DROP TABLE drift_checks;
                 UPDATE settings SET value = '{PRE_DRIFT_CHECKS_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a pre-drift_checks schema");
    }

    let storage = Storage::open(&path).expect("reopen");
    storage.create_session("s1", "/work").expect("session");
    storage
        .add_drift_check(&ok_check("s1", 1))
        .expect("the table exists after the upgrade");
    assert_eq!(storage.drift_check_counts().expect("counts").total, 1);
    assert_ne!(SCHEMA_VERSION.to_string(), PRE_DRIFT_CHECKS_VERSION);
}

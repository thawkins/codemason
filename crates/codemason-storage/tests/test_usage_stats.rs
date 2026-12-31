//! Tests for the cross-session usage aggregation (`Storage::usage_stats`).

use codemason_storage::storage::{RunCostSummaryRow, Storage};
use codemason_types::cost::{CostDetail, CostPart};

fn row(id: &str, session: &str, model: &str, cost: f64, age_days: i64) -> RunCostSummaryRow {
    RunCostSummaryRow {
        id: id.to_string(),
        session_id: session.to_string(),
        model_id: model.to_string(),
        input_tokens: 100,
        output_tokens: 10,
        total_cost_usd: cost,
        duration_ms: 1_000,
        created_at: (chrono::Utc::now() - chrono::Duration::days(age_days)).to_rfc3339(),
        detail: CostDetail::default(),
    }
}

fn seeded() -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("s-a", "/tmp/proj-a").unwrap();
    storage.create_session("s-b", "/tmp/proj-b").unwrap();
    for r in [
        row("1", "s-a", "model-x", 0.10, 0),
        row("2", "s-a", "model-x", 0.20, 10),
        row("3", "s-b", "model-x", 0.05, 0),
        row("4", "s-b", "model-y", 1.00, 0),
    ] {
        storage.create_run_cost_summary(&r).unwrap();
    }
    storage
}

#[test]
fn test_usage_stats_groups_by_model_ordered_by_cost() {
    let rows = seeded().usage_stats(None, None).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].model_id, "model-y");
    assert_eq!(rows[1].model_id, "model-x");
    assert_eq!(rows[1].runs, 3);
    assert_eq!(rows[1].sessions, 2);
    assert_eq!(rows[1].input_tokens, 300);
    assert_eq!(rows[1].output_tokens, 30);
    assert_eq!(rows[1].duration_ms, 3_000);
    assert!((rows[1].total_cost_usd - 0.35).abs() < 1e-9);
}

#[test]
fn test_usage_stats_since_excludes_older_runs() {
    let since = (chrono::Utc::now() - chrono::Duration::days(5)).to_rfc3339();
    let rows = seeded().usage_stats(Some(&since), None).unwrap();
    let x = rows.iter().find(|r| r.model_id == "model-x").unwrap();
    assert_eq!(x.runs, 2);
}

#[test]
fn test_usage_stats_directory_filter() {
    let rows = seeded().usage_stats(None, Some("/tmp/proj-a")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].model_id, "model-x");
    assert_eq!(rows[0].runs, 2);
}

#[test]
fn test_usage_session_count_is_distinct_across_models() {
    let storage = seeded();
    assert_eq!(storage.usage_session_count(None, None).unwrap(), 2);
    assert_eq!(
        storage
            .usage_session_count(None, Some("/tmp/proj-b"))
            .unwrap(),
        1
    );
}

/// The filters apply to the parts of a turn, to the requests outside a turn and
/// to the counts alike.
#[test]
fn test_usage_filters_with_cost_parts() {
    let part = |model: &str, cost_usd| CostPart {
        provider_id: "p".to_string(),
        model_id: model.to_string(),
        requests: 1,
        input_tokens: 100,
        output_tokens: 10,
        cost_usd,
        ..CostPart::default()
    };
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("s-a", "/tmp/proj-a").unwrap();
    storage.create_session("s-a2", "/tmp/proj-a").unwrap();
    storage.create_session("s-b", "/tmp/proj-b").unwrap();
    // The turns have two parts each, of model-x and model-y.
    for (id, session, cost, age_days) in [
        ("1", "s-a", 0.1, 0),
        ("2", "s-a", 0.2, 10),
        ("3", "s-b", 0.4, 0),
        ("4", "s-b", 0.8, 10),
    ] {
        let parts = [part("model-x", cost), part("model-y", 2.0 * cost)];
        storage
            .create_run_cost(&row(id, session, "model-x", 3.0 * cost, age_days), &parts)
            .unwrap();
    }
    // A manual compaction, now, in a session without a turn.
    storage
        .create_cost_parts("s-a2", &[part("model-x", 1.6)])
        .unwrap();

    let since = (chrono::Utc::now() - chrono::Duration::days(5)).to_rfc3339();
    let since = Some(since.as_str());
    let (a, b) = (Some("/tmp/proj-a"), Some("/tmp/proj-b"));
    // The cost and the runs of each model, then the runs and the sessions.
    for (since, directory, x, y, runs, sessions) in [
        (None, None, (3.1, 4), (3.0, 4), 4, 3),
        (since, None, (2.1, 2), (1.0, 2), 2, 3),
        (None, a, (1.9, 2), (0.6, 2), 2, 2),
        (None, b, (1.2, 2), (2.4, 2), 2, 1),
        (since, a, (1.7, 1), (0.2, 1), 1, 2),
        (since, b, (0.4, 1), (0.8, 1), 1, 1),
    ] {
        let case = format!("since {since:?} in {directory:?}");
        let rows = storage.usage_stats(since, directory).unwrap();
        assert_eq!(rows.len(), 2, "{case}");
        for (model, (cost, model_runs)) in [("model-x", x), ("model-y", y)] {
            let row = rows.iter().find(|r| r.model_id == model).unwrap();
            assert!((row.total_cost_usd - cost).abs() < 1e-9, "{case}: {row:?}");
            assert_eq!(row.runs, model_runs, "{case}: {model}");
        }
        let count = storage.usage_run_count(since, directory).unwrap();
        assert_eq!(count, runs, "{case}");
        let count = storage.usage_session_count(since, directory).unwrap();
        assert_eq!(count, sessions, "{case}");
    }
    assert_eq!(storage.usage_stats(None, Some("/tmp")).unwrap(), []);
    assert_eq!(storage.usage_run_count(None, Some("/tmp")).unwrap(), 0);
    assert_eq!(storage.usage_session_count(None, Some("/tmp")).unwrap(), 0);
}

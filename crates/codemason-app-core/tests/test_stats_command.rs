//! `/stats` slash-command tests: registration, parsing, report, errors.

use codemason_app_core::status_text;
use codemason_app_core::usage_stats::{StatsArgs, parse_stats_args, usage_stats_report};
use codemason_storage::storage::RunCostSummaryRow;
use codemason_types::cost::{CostDetail, CostPart, CostState};
use support::make_app;

mod support;

fn seed(storage: &codemason_storage::Storage, session: &str, dir: &str, model: &str, cost: f64) {
    storage
        .create_session(session, dir)
        .expect("create_session");
    storage
        .create_run_cost_summary(&RunCostSummaryRow {
            id: format!("rc-{session}-{model}"),
            session_id: session.to_string(),
            model_id: model.to_string(),
            input_tokens: 1_000,
            output_tokens: 200,
            total_cost_usd: cost,
            duration_ms: 65_000,
            created_at: chrono::Utc::now().to_rfc3339(),
            detail: CostDetail::default(),
        })
        .expect("create_run_cost_summary");
}

fn last_text(app: &codemason_app_core::app::App) -> String {
    app.session
        .messages
        .last()
        .expect("command should create a message")
        .text_content()
}

#[test]
fn test_stats_registered_in_slash_commands() {
    let def = codemason_app_core::app::SLASH_COMMANDS
        .iter()
        .find(|cmd| cmd.trigger == "stats")
        .expect("stats must be registered in SLASH_COMMANDS");
    for flag in ["--days", "--project", "--json"] {
        assert!(def.description.contains(flag), "{}", def.description);
    }
}

#[test]
fn test_parse_stats_args_accepts_all_forms() {
    assert_eq!(parse_stats_args([]), Ok(StatsArgs::default()));
    let expected = StatsArgs {
        days: Some(7),
        project: true,
        json: true,
    };
    assert_eq!(
        parse_stats_args(["--days", "7", "--project", "--json"]),
        Ok(expected)
    );
    assert_eq!(
        parse_stats_args(["--JSON", "--days=7", "--project"]),
        Ok(expected)
    );
}

#[test]
fn test_parse_stats_args_rejects_bad_input() {
    assert_eq!(parse_stats_args(["--days"]), Err("--days".to_string()));
    assert_eq!(parse_stats_args(["--days=0"]), Err("--days".to_string()));
    assert_eq!(parse_stats_args(["--days", "x"]), Err("--days".to_string()));
    assert_eq!(parse_stats_args(["wat"]), Err("wat".to_string()));
}

#[test]
fn test_report_table_lists_models_and_total() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed(&storage, "s1", "/tmp/stats-a", "model-x", 0.5);
    seed(&storage, "s2", "/tmp/stats-b", "model-y", 1.25);

    let report = usage_stats_report(
        &storage,
        &StatsArgs::default(),
        std::path::Path::new("/tmp/stats-a"),
    )
    .expect("report");
    assert!(report.contains("all time, all projects"), "{report}");
    assert!(
        report.contains("| model-y | 1 | 1 | 1000 | 200 | 1.2500 | 1m 05s |"),
        "{report}"
    );
    assert!(
        report.contains("| Total | 2 | 2 | 2000 | 400 | 1.7500 | 2m 10s |"),
        "{report}"
    );
}

#[test]
fn test_report_total_counts_a_turn_on_two_models_once() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    storage.create_session("s1", "/p").expect("create_session");
    let row = RunCostSummaryRow {
        id: "r".to_string(),
        session_id: "s1".to_string(),
        model_id: "model-x".to_string(),
        input_tokens: 200,
        output_tokens: 20,
        total_cost_usd: 0.5,
        duration_ms: 5_000,
        created_at: chrono::Utc::now().to_rfc3339(),
        detail: CostDetail::default(),
    };
    let part = |model: &str, cost_usd, state| CostPart {
        model_id: model.to_string(),
        input_tokens: 100,
        output_tokens: 10,
        cache_read_tokens: 50,
        cost_usd,
        state,
        ..CostPart::default()
    };
    let parts = [
        part("model-x", 0.5, CostState::Estimated),
        part("model-y", 0.0, CostState::Unknown),
    ];
    storage
        .create_run_cost(&row, &parts)
        .expect("create_run_cost");

    let args = StatsArgs {
        json: true,
        ..StatsArgs::default()
    };
    let report = usage_stats_report(&storage, &args, std::path::Path::new("/p")).expect("report");
    let value: serde_json::Value = serde_json::from_str(&report).expect("valid JSON");
    assert_eq!(value["models"].as_array().map(Vec::len), Some(2));
    assert_eq!(value["total"]["runs"], 1);
    assert_eq!(value["total"]["sessions"], 1);
    assert_eq!(value["total"]["duration_ms"], 5_000);
    assert_eq!(value["total"]["cache_read_tokens"], 100);
    assert_eq!(value["total"]["state"], "partial");
}

/// Stores a turn of a session of its own on `model`.
fn seed_state(storage: &codemason_storage::Storage, model: &str, cost: f64, state: CostState) {
    let session = format!("of-{model}");
    storage
        .create_session(&session, "/p")
        .expect("create_session");
    storage
        .create_run_cost_summary(&RunCostSummaryRow {
            id: session.clone(),
            session_id: session,
            model_id: model.to_string(),
            input_tokens: 1_000,
            output_tokens: 200,
            total_cost_usd: cost,
            duration_ms: 5_000,
            created_at: chrono::Utc::now().to_rfc3339(),
            detail: CostDetail {
                state,
                cache_read_tokens: 300,
                ..CostDetail::default()
            },
        })
        .expect("create_run_cost_summary");
}

/// The cost column of the row of `model`.
fn cost_cell(storage: &codemason_storage::Storage, model: &str) -> String {
    let report = usage_stats_report(storage, &StatsArgs::default(), std::path::Path::new("/p"))
        .expect("report");
    let start = format!("| {model} |");
    let row = report.lines().find(|line| line.starts_with(&start));
    let row = row.unwrap_or_else(|| panic!("no {model} in {report}"));
    row.split('|').nth(6).expect("cost").trim().to_string()
}

#[test]
fn test_report_table_shows_what_is_not_known() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed_state(&storage, "charged", 0.5, CostState::Actual);
    seed_state(&storage, "tiny", 0.000_01, CostState::Actual);
    seed_state(&storage, "gratis", 0.0, CostState::Free);
    seed_state(&storage, "local", 0.0, CostState::NotBilled);
    assert_eq!(cost_cell(&storage, "charged"), "0.5000");
    assert_eq!(cost_cell(&storage, "tiny"), "<0.0001");
    assert_eq!(cost_cell(&storage, "gratis"), "free");
    assert_eq!(cost_cell(&storage, "local"), "not billed");
    assert_eq!(cost_cell(&storage, "Total"), "0.5000");

    seed_state(&storage, "new", 0.0, CostState::Unknown);
    assert_eq!(cost_cell(&storage, "new"), "cost unknown");
    assert_eq!(cost_cell(&storage, "Total"), "at least $0.5000");
}

/// The cells have plain numbers, so a line says which of them are estimates.
#[test]
fn test_report_says_that_costs_are_estimates() {
    const LINE: &str =
        "\n\nCosts are estimates from list prices unless the provider reported the charge.\n";
    let report = |storage: &codemason_storage::Storage| {
        usage_stats_report(storage, &StatsArgs::default(), std::path::Path::new("/p"))
            .expect("report")
    };
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    assert!(!report(&storage).contains("estimates"));
    // The total is partial here, and still without any estimate.
    seed_state(&storage, "charged", 0.5, CostState::Actual);
    seed_state(&storage, "gratis", 0.0, CostState::Free);
    seed_state(&storage, "new", 0.0, CostState::Unknown);
    seed_state(&storage, "local", 0.0, CostState::NotBilled);
    let text = report(&storage);
    assert!(!text.contains("estimates"), "{text}");

    seed_state(&storage, "listed", 0.25, CostState::Estimated);
    let text = report(&storage);
    assert!(text.ends_with(LINE), "{text}");
    assert_eq!(cost_cell(&storage, "listed"), "0.2500");
}

/// A cost that is known in part can have an estimate in it.
#[test]
fn test_report_says_that_a_partial_cost_can_be_an_estimate() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed_state(&storage, "listed", 0.25, CostState::Partial);
    let text = usage_stats_report(&storage, &StatsArgs::default(), std::path::Path::new("/p"))
        .expect("report");
    assert!(
        text.contains("Costs are estimates from list prices"),
        "{text}"
    );
}

#[test]
fn test_report_total_of_unknown_costs_is_unknown() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed_state(&storage, "new", 0.0, CostState::Unknown);
    assert_eq!(cost_cell(&storage, "Total"), "cost unknown");
}

#[test]
fn test_report_json_has_the_state_and_the_cached_tokens() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed_state(&storage, "charged", 0.5, CostState::Actual);
    seed_state(&storage, "new", 0.0, CostState::Unknown);
    let args = StatsArgs {
        json: true,
        ..StatsArgs::default()
    };
    let report = usage_stats_report(&storage, &args, std::path::Path::new("/p")).expect("report");
    let value: serde_json::Value = serde_json::from_str(&report).expect("valid JSON");
    for (row, state, cached) in [
        (&value["models"][0], "actual", 300),
        (&value["models"][1], "unknown", 300),
        (&value["total"], "partial", 600),
    ] {
        assert_eq!(row["state"], state, "{report}");
        assert_eq!(row["cache_read_tokens"], cached, "{report}");
    }
}

#[test]
fn test_report_project_filter_and_json() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    seed(&storage, "s1", "/tmp/stats-a", "model-x", 0.5);
    seed(&storage, "s2", "/tmp/stats-b", "model-y", 1.25);

    let args = StatsArgs {
        days: Some(30),
        project: true,
        json: true,
    };
    let report =
        usage_stats_report(&storage, &args, std::path::Path::new("/tmp/stats-a")).expect("report");
    let value: serde_json::Value = serde_json::from_str(&report).expect("valid JSON");
    assert_eq!(value["days"], 30);
    assert_eq!(value["project"], "/tmp/stats-a");
    assert_eq!(value["models"].as_array().map(Vec::len), Some(1));
    assert_eq!(value["models"][0]["model_id"], "model-x");
    assert_eq!(value["total"]["sessions"], 1);
}

#[test]
fn test_report_empty_database() {
    let storage = codemason_storage::Storage::open_in_memory().expect("storage");
    let report = usage_stats_report(&storage, &StatsArgs::default(), std::path::Path::new("/x"))
        .expect("report");
    assert!(
        report.contains("No completed agent runs recorded."),
        "{report}"
    );
}

#[tokio::test]
async fn test_stats_command_renders_report() {
    let mut app = make_app();
    seed(&app.storage, "s1", "/tmp/stats-cmd", "model-x", 0.5);

    app.execute_slash_command("/stats --days 7").await;

    let text = last_text(&app);
    assert!(
        text.starts_with("From: /stats\n\n## Usage - last 7 day(s)"),
        "{text}"
    );
    assert!(text.contains("model-x"), "{text}");
    assert_eq!(app.status, status_text::STATS);
}

#[tokio::test]
async fn test_stats_help_and_bad_argument() {
    let mut app = make_app();

    app.execute_slash_command("/stats help").await;
    let text = last_text(&app);
    assert!(text.starts_with("From: /stats help"), "{text}");
    assert!(text.contains("--project"), "{text}");
    assert_eq!(app.status, status_text::STATS_HELP);

    app.execute_slash_command("/stats --bogus").await;
    let text = last_text(&app);
    assert!(text.contains("Unrecognised argument `--bogus`"), "{text}");
    assert_eq!(app.status, status_text::STATS_USAGE);
}

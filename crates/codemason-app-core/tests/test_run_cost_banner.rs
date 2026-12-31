//! TUI tests for the `Event::RunCostSummary` handler (T-013, FR-012).
//!
//! Verifies that receiving a `RunCostSummary` event for the current session:
//!  - populates the transient `run_cost_banner` with the one-line summary,
//!  - logs the full summary (with model + ms) to the log panel,
//!  - is ignored for other sessions,
//!  - and that any keypress dismisses the banner.

use crate::term_events::CrosstermAppExt;
use codemason_agent::event::Event;
use codemason_app_core::app::LogLevel;
use codemason_storage::storage::{RunCostSummaryRow, SessionKind};
use codemason_types::cost::{CostDetail, CostState};

#[path = "support/mod.rs"]
mod support;

/// A `RunCostSummary` for the current session should set the banner and log.
#[tokio::test]
async fn test_run_cost_summary_sets_banner_and_logs() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());

    app.handle_event(Event::RunCostSummary {
        session_id: "s1".to_string(),
        model_id: "gpt-4o".to_string(),
        input_tokens: 1234,
        output_tokens: 567,
        total_cost_usd: 0.012_345_6,
        duration_ms: 4_250,
        detail: codemason_types::cost::CostDetail::default(),
    })
    .await;

    let banner = app
        .session
        .run_cost_banner
        .as_ref()
        .expect("banner should be populated");
    assert!(
        banner.contains("* run complete"),
        "banner should start with the run-complete marker, got: {banner}"
    );
    assert!(
        banner.contains("1234+567 tokens"),
        "banner should show in+out token counts, got: {banner}"
    );
    assert!(
        banner.contains("$0.0123"),
        "banner should show the cost, got: {banner}"
    );
    assert!(
        banner.contains("4.2s") || banner.contains("4.3s"),
        "banner should show duration in seconds (1 decimal), got: {banner}"
    );

    let entry = app.log_entries.last().expect("log entry should be added");
    assert_eq!(entry.level, LogLevel::Info);
    assert!(
        entry.message.contains("gpt-4o"),
        "log should record the model id, got: {}",
        entry.message
    );
    assert!(
        entry.message.contains("4250ms"),
        "log should record the millisecond duration, got: {}",
        entry.message
    );
    assert!(
        entry.message.contains("1234in / 567out"),
        "log should record token split, got: {}",
        entry.message
    );
}

/// A `RunCostSummary` for a different session should be ignored entirely.
#[tokio::test]
async fn test_run_cost_summary_other_session_is_ignored() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());

    app.handle_event(Event::RunCostSummary {
        session_id: "s2".to_string(),
        model_id: "gpt-4o".to_string(),
        input_tokens: 100,
        output_tokens: 50,
        total_cost_usd: 0.01,
        duration_ms: 1_000,
        detail: codemason_types::cost::CostDetail::default(),
    })
    .await;

    assert!(
        app.session.run_cost_banner.is_none(),
        "banner should not be set for another session"
    );
    assert!(
        app.log_entries.is_empty(),
        "no log entry should be added for another session"
    );
}

/// A non-character keypress (Esc) should dismiss the transient run-cost banner
/// and be consumed.
#[tokio::test]
async fn test_run_cost_banner_dismissed_on_keypress() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.run_cost_banner = Some("⟡ run complete · 1+2 tokens · $0.01 · 1.0s".to_string());

    // Drive the real key-dispatch path; the first keypress is consumed to
    // dismiss the banner.
    app.handle_key_event(crate::term_events::KeyEvent::from(
        crate::term_events::KeyCode::Esc,
    ))
    .await;

    assert!(
        app.session.run_cost_banner.is_none(),
        "banner should be cleared after a keypress"
    );
}

/// A plain printable character should dismiss the banner AND be added to the
/// input buffer so the first typed character is not lost (fix for first-char
/// loss after run completion).
#[tokio::test]
async fn test_run_cost_banner_printable_char_not_consumed() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.run_cost_banner = Some("⟡ run complete · 1+2 tokens · $0.01 · 1.0s".to_string());

    // A plain printable character - no control/alt modifiers.
    let key = crate::term_events::KeyEvent::new(
        crate::term_events::KeyCode::Char('h'),
        crate::term_events::KeyModifiers::NONE,
    );
    app.handle_key_event(key).await;

    // Banner should be cleared.
    assert!(
        app.session.run_cost_banner.is_none(),
        "banner should be cleared after a printable keypress"
    );
    // The character should have been inserted into the input buffer.
    assert_eq!(
        app.session.input, "h",
        "the first printable character should be added to the input, not consumed"
    );
}

/// The banner field defaults to `None` on a freshly constructed `App`.
#[test]
fn test_run_cost_banner_defaults_none() {
    let app = support::make_app();
    assert!(app.session.run_cost_banner.is_none());
}

/// Sends the summary of a turn of `s1` that took 4.25 s, and returns the banner
/// and the line of the log.
async fn summarised(
    app: &mut codemason_app_core::app::App,
    total_cost_usd: f64,
    state: CostState,
    cache_read_tokens: u64,
) -> (String, String) {
    app.session.session_id = Some("s1".to_string());
    app.handle_event(Event::RunCostSummary {
        session_id: "s1".to_string(),
        model_id: "gpt-4o".to_string(),
        input_tokens: 1234,
        output_tokens: 567,
        total_cost_usd,
        duration_ms: 4_250,
        detail: CostDetail {
            state,
            cache_read_tokens,
            ..CostDetail::default()
        },
    })
    .await;
    let banner = app.session.run_cost_banner.clone().expect("banner");
    let logged = app.log_entries.last().expect("log entry").message.clone();
    (banner, logged)
}

#[tokio::test]
async fn test_run_cost_banner_shows_how_much_is_known() {
    for (state, usd, banner, logged) in [
        (CostState::Estimated, 0.0123, "~$0.0123 * ", "~$0.012300 * "),
        (CostState::Actual, 0.0123, "$0.0123 * ", "$0.012300 * "),
        (
            CostState::Partial,
            0.0123,
            "at least $0.0123 * ",
            "at least $0.012300 * ",
        ),
        (
            CostState::Unknown,
            0.0,
            "cost unknown * ",
            "cost unknown * ",
        ),
        (CostState::Free, 0.0, "free * ", "free * "),
        (CostState::NotBilled, 0.0, "", ""),
    ] {
        let mut app = support::make_app();
        let shown = summarised(&mut app, usd, state, 0).await;
        assert_eq!(
            shown,
            (
                format!("* run complete * 1234+567 tokens * {banner}4.2s"),
                format!(
                    "* run complete * 1234in / 567out tokens * model gpt-4o * {logged}4250ms (4.25s)"
                ),
            ),
            "{state:?}"
        );
    }
}

#[tokio::test]
async fn test_run_cost_log_line_has_the_cached_tokens() {
    let mut app = support::make_app();
    let (banner, logged) = summarised(&mut app, 0.0123, CostState::Estimated, 1_040).await;
    assert!(!banner.contains("cached"), "{banner}");
    assert!(
        logged.contains("1234in / 567out tokens (1040 cached) * model"),
        "{logged}"
    );
}

/// The banner has what the sub-agents cost that ended during the turn, which
/// began 4.25 s ago.
#[tokio::test]
async fn test_run_cost_banner_has_the_subagents_of_the_turn() {
    let mut app = support::make_app();
    let storage = std::sync::Arc::clone(&app.storage);
    storage.create_session("s1", "/tmp/p").expect("session");
    let child = |id: &str, seconds_ago: i64, cost_usd: f64, state| {
        storage
            .create_session_with(id, "/tmp/p", Some("s1"), SessionKind::Subagent)
            .expect("sub-agent");
        let row = RunCostSummaryRow {
            id: id.to_string(),
            session_id: id.to_string(),
            model_id: "m".to_string(),
            input_tokens: 10,
            output_tokens: 1,
            total_cost_usd: cost_usd,
            duration_ms: 500,
            created_at: (chrono::Utc::now() - chrono::TimeDelta::seconds(seconds_ago)).to_rfc3339(),
            detail: CostDetail {
                state,
                ..CostDetail::default()
            },
        };
        storage.create_run_cost_summary(&row).expect("cost");
    };

    child("before", 60, 5.0, CostState::Actual);
    let (banner, _) = summarised(&mut app, 0.0462, CostState::Estimated, 0).await;
    assert!(banner.contains(" * ~$0.0462 * "), "{banner}");

    // It has no charge, so there is nothing to show.
    child("local", 1, 0.0, CostState::NotBilled);
    let (banner, _) = summarised(&mut app, 0.0462, CostState::Estimated, 0).await;
    assert!(banner.contains(" * ~$0.0462 * "), "{banner}");

    child("during", 1, 0.113, CostState::Estimated);
    let (banner, logged) = summarised(&mut app, 0.0462, CostState::Estimated, 0).await;
    assert!(
        banner.contains(" * ~$0.0462 + sub-agents ~$0.1130 * "),
        "{banner}"
    );
    assert!(
        logged.contains(" * ~$0.046200 + sub-agents ~$0.113000 * "),
        "{logged}"
    );

    let (banner, _) = summarised(&mut app, 0.0, CostState::NotBilled, 0).await;
    assert!(
        banner.contains(" tokens * sub-agents ~$0.1130 * "),
        "{banner}"
    );
}

/// Costs of sub-agents that cannot be read are not left out in silence.
#[tokio::test]
async fn test_run_cost_banner_says_that_the_subagents_are_not_known() {
    let mut app = support::make_app();
    let storage = std::sync::Arc::clone(&app.storage);
    storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("ALTER TABLE run_cost_parts RENAME TO gone")
        .expect("break the table");
    let (banner, logged) = summarised(&mut app, 0.0462, CostState::Estimated, 0).await;
    assert!(
        banner.contains(" * ~$0.0462 + sub-agents cost unknown * "),
        "{banner}"
    );
    assert!(
        logged.contains(" * ~$0.046200 + sub-agents cost unknown * "),
        "{logged}"
    );
}

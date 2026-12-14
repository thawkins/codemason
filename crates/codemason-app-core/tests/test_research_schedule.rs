//! Tests for scheduled research updates (`app::research_schedule`): the cron
//! prompt encoding, the findings diff behind the change alert, the alert's
//! event-bus round trip, and the `/research schedule` / `unschedule` App
//! methods built on the cron table.

mod support;

use codemason_app_core::app::research_schedule::{
    NOTIFY_ALWAYS_FLAG, RESEARCH_CRON_AGENT, ResearchAlert, diff_findings,
    parse_research_cron_prompt, research_cron_id, research_cron_prompt, schedule_for,
    schedule_preview,
};
use codemason_types::event::Event;

/// A report with one finding per headline, in the shape the deck parser reads.
fn report(headlines: &[&str]) -> String {
    let mut text = String::from("# Report\n\n## Findings\n\n");
    for (index, headline) in headlines.iter().enumerate() {
        text.push_str(&format!(
            "### **Finding {}** - {headline}\n\n**Observation:**\nA body.\n\n",
            index + 1
        ));
    }
    text
}

#[test]
fn test_research_schedule_prompt_round_trips() {
    let plain = research_cron_prompt("ai-tools", false);
    assert_eq!(plain, "/research update ai-tools");
    assert_eq!(
        parse_research_cron_prompt(&plain),
        Some(("ai-tools".to_string(), false))
    );
    let always = research_cron_prompt("ai-tools", true);
    assert!(always.ends_with(NOTIFY_ALWAYS_FLAG));
    assert_eq!(
        parse_research_cron_prompt(&always),
        Some(("ai-tools".to_string(), true))
    );
    assert_eq!(research_cron_id("ai-tools"), "research-ai-tools");
}

#[test]
fn test_research_schedule_prompt_rejects_other_commands() {
    assert_eq!(parse_research_cron_prompt("/research open ai-tools"), None);
    assert_eq!(parse_research_cron_prompt("/research update"), None);
    assert_eq!(
        parse_research_cron_prompt("/research update ai-tools --force"),
        None
    );
    assert_eq!(parse_research_cron_prompt("summarise the repo"), None);
}

#[test]
fn test_research_schedule_cadence_words_map_to_cron_schedules() {
    assert_eq!(schedule_for("daily"), "every 1d");
    assert_eq!(schedule_for("Weekly"), "every 7d");
    assert_eq!(schedule_for("monthly"), "every 30d");
    assert_eq!(schedule_for(" every 2d "), "every 2d");
}

#[test]
fn test_research_schedule_diff_counts_new_findings() {
    let older = report(&["Prices fell"]);
    let newer = report(&["Prices fell", "A new vendor entered"]);
    let changes = diff_findings("ai-tools", &older, &newer);
    assert_eq!(changes.changed, 1, "{}", changes.markdown);
    assert!(changes.markdown.contains("A new vendor entered"));
    assert!(!changes.markdown.contains("Prices fell"));
}

#[test]
fn test_research_schedule_identical_reports_have_no_changes() {
    let text = report(&["Prices fell", "A new vendor entered"]);
    let changes = diff_findings("ai-tools", &text, &text);
    assert_eq!(changes.changed, 0);
    assert!(changes.markdown.contains("No findings changed"));
}

#[test]
fn test_research_schedule_first_report_counts_every_finding() {
    let changes = diff_findings("ai-tools", "", &report(&["One", "Two"]));
    assert_eq!(changes.changed, 2);
}

#[test]
fn test_research_alert_notice_round_trips() {
    let alert = ResearchAlert {
        name: "ai-tools".to_string(),
        changed: 3,
        changes_path: Some("research/ai-tools/CHANGES-2026-12-14.md".into()),
    };
    assert_eq!(ResearchAlert::from_notice(&alert.to_notice()), Some(alert));
    assert_eq!(ResearchAlert::from_notice("plain notice"), None);
}

#[tokio::test]
async fn test_research_alert_event_sets_the_app_alert_whatever_the_session() {
    let mut app = support::make_app();
    let alert = ResearchAlert {
        name: "ai-tools".to_string(),
        changed: 2,
        changes_path: None,
    };
    app.handle_event(Event::AgentNotice {
        session_id: String::new(),
        message: alert.to_notice(),
    })
    .await;
    assert_eq!(app.research_alert, Some(alert));
    assert!(app.status.contains("2 items changed"), "{}", app.status);
}

/// An App whose research root holds an item named `name`.
fn app_with_item(name: &str) -> (codemason_app_core::app::App, tempfile::TempDir) {
    let dir = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("research").join(name)).expect("item dir");
    let mut app = support::make_app();
    app.cwd_path = dir.path().to_path_buf();
    (app, dir)
}

#[test]
fn test_research_schedule_creates_a_research_cron_event() {
    let (mut app, _dir) = app_with_item("ai-tools");
    let line = app
        .research_schedule("ai-tools", "weekly", false)
        .expect("scheduled");
    assert!(line.contains("research-ai-tools"), "{line}");
    let row = app
        .storage
        .get_cron_event("research-ai-tools")
        .expect("read")
        .expect("stored");
    assert_eq!(row.agent_type, RESEARCH_CRON_AGENT);
    assert_eq!(row.prompt, "/research update ai-tools");
    assert_eq!(row.schedule_raw, "every 7d");
    let schedules = app.research_schedules();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0].0, "ai-tools");
    assert!(schedules[0].1.starts_with("next "), "{}", schedules[0].1);
}

#[test]
fn test_research_schedule_replaces_an_existing_schedule() {
    let (mut app, _dir) = app_with_item("ai-tools");
    app.research_schedule("ai-tools", "daily", false)
        .expect("first");
    app.research_schedule("ai-tools", "monthly", true)
        .expect("second");
    let row = app
        .storage
        .get_cron_event("research-ai-tools")
        .expect("read")
        .expect("stored");
    assert_eq!(row.schedule_raw, "every 30d");
    assert!(row.prompt.ends_with(NOTIFY_ALWAYS_FLAG));
}

#[test]
fn test_research_schedule_refuses_an_unknown_item_and_a_bad_schedule() {
    let (mut app, _dir) = app_with_item("ai-tools");
    let missing = app
        .research_schedule("no-such-item", "daily", false)
        .expect_err("unknown item");
    assert!(missing.contains("no-such-item"), "{missing}");
    let bad = app
        .research_schedule("ai-tools", "fortnightly", false)
        .expect_err("bad schedule");
    assert!(bad.contains("fortnightly"), "{bad}");
    assert_eq!(app.research_schedules(), Vec::<(String, String)>::new());
}

/// PR 263 review: a bad cadence for an item that is already scheduled leaves
/// the old schedule in place; it used to be deleted before the new one was
/// refused.
#[test]
fn test_research_schedule_bad_replacement_keeps_the_old_schedule() {
    let (mut app, _dir) = app_with_item("ai-tools");
    app.research_schedule("ai-tools", "weekly", false)
        .expect("scheduled");
    app.research_schedule("ai-tools", "fortnightly", false)
        .expect_err("bad schedule");
    let row = app
        .storage
        .get_cron_event("research-ai-tools")
        .expect("read")
        .expect("still stored");
    assert_eq!(row.schedule_raw, "every 7d");
}

/// PR 263 review: Run now of a research schedule is refused while the item
/// is held by another run (here a claim standing in for an interactive run
/// or a scheduled update), instead of starting a second writer.
#[tokio::test]
async fn test_research_schedule_run_now_refuses_a_busy_item() {
    let (mut app, dir) = app_with_item("ai-tools");
    app.research_schedule("ai-tools", "weekly", false)
        .expect("scheduled");
    let held = codemason_research::run_claim::ItemRunClaim::try_claim(
        &dir.path().join("research"),
        "ai-tools",
    )
    .expect("claim");
    let refused = app
        .cron_run_now(&research_cron_id("ai-tools"))
        .await
        .expect_err("busy item");
    assert!(refused.contains("already being run"), "{refused}");
    drop(held);
}

#[test]
fn test_research_unschedule_removes_the_event() {
    let (mut app, _dir) = app_with_item("ai-tools");
    app.research_schedule("ai-tools", "daily", false)
        .expect("scheduled");
    app.research_unschedule("ai-tools").expect("removed");
    assert_eq!(app.research_schedules(), Vec::<(String, String)>::new());
    assert!(app.research_unschedule("ai-tools").is_err());
}

/// Gap G3: the Custom schedule preview accepts what the scheduler parses and
/// says why it refuses anything else.
#[test]
fn test_research_schedule_preview() {
    assert!(
        schedule_preview("every 12h")
            .expect("valid")
            .starts_with("Next run: ")
    );
    assert!(schedule_preview("sometimes").is_err());
    assert!(schedule_preview("").is_err());
}

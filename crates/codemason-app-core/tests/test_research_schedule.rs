//! Tests for scheduled research updates (`app::research_schedule`): the job
//! prompt encoding, the findings diff behind the change alert, the alert's
//! event-bus round trip, and the `/research schedule` / `unschedule` App
//! methods built on the scheduled jobs.

mod support;

use std::path::{Path, PathBuf};

use codemason_agent::scheduled::ListedJob;
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_app_core::app::research_schedule::{
    BeforeRun, NOTIFY_ALWAYS_FLAG, RESEARCH_ALERT_PREFIX, ResearchAlert, changes_file,
    diff_findings, form_span_warning, parse_research_job_prompt, research_job_id,
    research_job_prompt, schedule_for, schedule_preview, span_warning,
};
use codemason_research::ResearchName;
use codemason_research::recipe::ResearchKind;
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
    let plain = research_job_prompt("ai-tools", false);
    assert_eq!(plain, "/research update ai-tools");
    assert_eq!(
        parse_research_job_prompt(&plain),
        Some(("ai-tools".to_string(), false))
    );
    let always = research_job_prompt("ai-tools", true);
    assert!(always.ends_with(NOTIFY_ALWAYS_FLAG));
    assert_eq!(
        parse_research_job_prompt(&always),
        Some(("ai-tools".to_string(), true))
    );
    assert_eq!(research_job_id("ai-tools"), "research-ai-tools");
}

#[test]
fn test_research_schedule_prompt_rejects_other_commands() {
    assert_eq!(parse_research_job_prompt("/research open ai-tools"), None);
    assert_eq!(parse_research_job_prompt("/research update"), None);
    assert_eq!(
        parse_research_job_prompt("/research update ai-tools --force"),
        None
    );
    assert_eq!(parse_research_job_prompt("summarise the repo"), None);
}

#[test]
fn test_research_schedule_cadence_words_map_to_schedules() {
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
        summary: None,
        directory: None,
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
        summary: None,
        directory: None,
    };
    app.handle_event(Event::AgentNotice {
        session_id: String::new(),
        message: alert.to_notice(),
    })
    .await;
    assert_eq!(app.research_alert.as_ref(), Some(&alert));
    assert_eq!(app.status, alert.message(&app.cwd_path));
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
fn test_research_schedule_creates_a_research_job() {
    let (mut app, _dir) = app_with_item("ai-tools");
    let line = app
        .research_schedule("ai-tools", "weekly", false)
        .expect("scheduled");
    assert!(line.contains("research-ai-tools"), "{line}");
    let row = app
        .storage
        .app_job("research-ai-tools")
        .expect("read")
        .expect("stored");
    assert_eq!(agent_and_prompt(&row).0, RESEARCH_AGENT);
    assert_eq!(agent_and_prompt(&row).1, "/research update ai-tools");
    assert_eq!(row.schedule, "every 7d");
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
        .app_job("research-ai-tools")
        .expect("read")
        .expect("stored");
    assert_eq!(row.schedule, "every 30d");
    assert!(agent_and_prompt(&row).1.ends_with(NOTIFY_ALWAYS_FLAG));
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
        .app_job("research-ai-tools")
        .expect("read")
        .expect("still stored");
    assert_eq!(row.schedule, "every 7d");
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
        .scheduled_run_now(&research_job_id("ai-tools"))
        .await
        .expect_err("busy item");
    assert!(refused.contains("already being run"), "{refused}");
    drop(held);
}

#[test]
fn test_research_unschedule_removes_the_job() {
    let (mut app, _dir) = app_with_item("ai-tools");
    app.research_schedule("ai-tools", "daily", false)
        .expect("scheduled");
    app.research_unschedule("ai-tools").expect("removed");
    assert_eq!(app.research_schedules(), Vec::<(String, String)>::new());
    assert_eq!(
        app.research_unschedule("ai-tools"),
        Err("research/ai-tools is not scheduled".to_string())
    );
}

/// A job of the config may have the id that a research schedule takes.
#[test]
fn a_config_job_of_the_same_name_is_not_in_the_way() {
    let (mut app, _dir) = app_with_item("tides");
    let config = r#"{ "scheduled": { "jobs": [
        { "id": "research-tides", "trigger": { "kind": "webhook" } }
    ] } }"#;
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: std::sync::Arc::new(serde_json::from_str(config).expect("a valid config")),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
    let sources = |app: &codemason_app_core::app::App| -> Vec<String> {
        let jobs = app.scheduled_jobs().expect("read");
        jobs.iter().map(ListedJob::key).collect()
    };
    let config_only = ["config:research-tides"];
    assert_eq!(sources(&app), config_only);

    app.research_unschedule("tides")
        .expect_err("only the config has such a job");
    app.research_schedule("tides", "weekly", false)
        .expect("scheduled");
    app.research_schedule("tides", "daily", false)
        .expect("rescheduled");
    assert_eq!(sources(&app), ["app:research-tides", config_only[0]]);
    let job = app.storage.app_job("research-tides").expect("read");
    assert_eq!(job.expect("stored").schedule, "every 1d");

    app.research_unschedule("tides").expect("unscheduled");
    assert_eq!(sources(&app), config_only);
}

/// An App in project B, whose item `tides` project A of the same database has
/// scheduled, that schedule, and the two folders.
fn app_beside_a_schedule() -> (
    codemason_app_core::app::App,
    codemason_types::AppJob,
    [tempfile::TempDir; 2],
) {
    let (mut app, a) = app_with_item("tides");
    app.research_schedule("tides", "weekly", false)
        .expect("scheduled by A");
    let theirs = app.storage.app_job("research-tides").expect("read");
    let b = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(b.path().join("research/tides")).expect("item dir");
    app.cwd_path = b.path().to_path_buf();
    (app, theirs.expect("stored"), [a, b])
}

/// What B is told, naming the folder of A.
fn scheduled_by(job: &codemason_types::AppJob) -> Result<String, String> {
    Err(format!(
        "research/tides is already scheduled by {}",
        job.directory
    ))
}

#[test]
fn a_schedule_of_another_project_is_not_replaced() {
    let (mut app, theirs, [a, _b]) = app_beside_a_schedule();
    let folder = dunce::canonicalize(a.path()).expect("canonical");
    assert_eq!(theirs.directory, folder.display().to_string());

    let refused = app.research_schedule("tides", "daily", true);

    assert_eq!(refused, scheduled_by(&theirs));
    let jobs = app.storage.list_app_jobs().expect("read");
    assert_eq!(jobs, [theirs]);
}

#[test]
fn a_schedule_of_another_project_is_not_removed() {
    let (mut app, theirs, [a, _b]) = app_beside_a_schedule();

    let refused = app.research_unschedule("tides");

    assert_eq!(refused, scheduled_by(&theirs));
    let jobs = app.storage.list_app_jobs().expect("read");
    assert_eq!(jobs, [theirs]);

    // A itself may, also when its folder is spelled another way.
    app.cwd_path = a.path().join("research").join("..");
    app.research_unschedule("tides").expect("removed by A");
    assert_eq!(app.storage.list_app_jobs().expect("read"), []);
}

#[test]
fn only_schedules_of_the_open_project_are_listed() {
    let (mut app, _theirs, [a, b]) = app_beside_a_schedule();
    std::fs::create_dir_all(b.path().join("research/winds")).expect("item dir");
    app.research_schedule("winds", "daily", false)
        .expect("scheduled by B");
    let listed = |app: &codemason_app_core::app::App| -> Vec<String> {
        let schedules = app.research_schedules();
        schedules.into_iter().map(|(name, _)| name).collect()
    };

    assert_eq!(listed(&app), ["winds"]);
    app.cwd_path = a.path().to_path_buf();
    assert_eq!(listed(&app), ["tides"]);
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

#[test]
fn an_alert_of_another_project_names_its_folder() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(&a).expect("a");
    std::fs::create_dir_all(&b).expect("b");
    let alert = ResearchAlert {
        name: "tides".to_string(),
        changed: 1,
        changes_path: Some(a.join("research/tides/CHANGES-2026-12-26.md")),
        summary: None,
        directory: Some(a.clone()),
    };
    let line = "Scheduled update of tides: 1 item changed";

    assert_eq!(alert.message(&a), line);
    assert!(alert.is_of(&a));
    // However the open folder is spelled.
    assert!(alert.is_of(&b.join("..").join("a")));
    assert_eq!(alert.message(&b), format!("{line} (in {})", a.display()));
    assert!(!alert.is_of(&b));
    assert_eq!(ResearchAlert::from_notice(&alert.to_notice()), Some(alert));
}

// ---------------------------------------------------------------------------
// What a finished run alerts about
// ---------------------------------------------------------------------------

/// The research folder of an item `ai-tools`.
struct Item(tempfile::TempDir);

impl Item {
    fn new() -> Self {
        let item = Self(crate::test_temp_dir().expect("temp dir"));
        std::fs::create_dir_all(item.dir()).expect("item dir");
        item
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("ai-tools")
    }

    fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.dir().join(file);
        std::fs::write(&path, text).expect(file);
        path
    }

    /// The newsletter of `edition`, with its snapshot.
    fn newsletter(&self, edition: &str, counts: &str) -> PathBuf {
        self.write(&format!("SNAPSHOT-{edition}.json"), "{}");
        let text = format!("---\nedition: {edition}\ncounts: {counts}\n---\n\n# News\n");
        self.write(&format!("UPDATE-{edition}.md"), &text)
    }

    /// Write today's comparison of two cars: the price of the first one, and
    /// the scores of both.
    fn comparison(&self, price: &str, scores: [u8; 2]) -> PathBuf {
        let cell = |value: &str| {
            serde_json::json!({"state": "single", "chosen": 0, "values": [{
                "value": value, "quote": value, "url": "https://a.com/1",
                "title": "About", "site": "a.com", "published": null,
            }]})
        };
        let option = |name: &str| serde_json::json!({"name": name, "sites": 1, "yours": false});
        let text = serde_json::json!({
            "version": 1,
            "topic": "small SUVs",
            "plan": {
                "kind": "compare",
                "ranked_by": "",
                "alternatives": [option("Ford Puma"), option("Kia Niro")],
                "also_seen": [],
                "item_kind": "car",
                "properties": [
                    {"name": "Price", "look_for": "", "better": "lower", "weight": 1},
                ],
            },
            "cells": [[cell(price)], [cell("29,000 GBP")]],
            "scores": [[scores[0]], [scores[1]]],
        });
        self.write("COMPARISON-2026-12-22.json", &text.to_string())
    }

    async fn before(&self, kind: ResearchKind) -> BeforeRun {
        let name = ResearchName::try_new("ai-tools").expect("name");
        BeforeRun::read(self.0.path(), &name, kind, false).await
    }

    /// The text of the only `CHANGES-*` file, or `None` when there is none.
    fn changes(&self) -> Option<String> {
        let entries = std::fs::read_dir(self.dir()).expect("item dir");
        let mut found = entries
            .map(|entry| entry.expect("entry").path())
            .filter(|path| file_name(path).starts_with("CHANGES-"));
        let path = found.next()?;
        assert_eq!(found.next(), None);
        Some(std::fs::read_to_string(path).expect("changes"))
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[tokio::test]
async fn test_tracker_schedule_alerts_with_newsletter_counts() {
    let item = Item::new();
    let before = item.before(ResearchKind::Track).await;
    let counts = "4 added, 2 changed, 1 removed, 3 not confirmed";
    let path = item.newsletter("2026-12-22-2", counts);
    // A later one, which is not of this run.
    item.newsletter(
        "2026-12-23",
        "9 added, 0 changed, 0 removed, 0 not confirmed",
    );
    let alert = before.alert(Some(&path), Some(counts), false).await;
    let alert = alert.expect("read").expect("an alert");
    let opens = alert.changes_path.clone().expect("a path");
    assert!(opens.ends_with("ai-tools/UPDATE-2026-12-22-2.md"));
    assert_eq!(alert.summary.as_deref(), Some(counts));
    assert_eq!(alert.changed, 7);
    let message = format!("Scheduled update of ai-tools: {counts}");
    assert_eq!(alert.message(Path::new("/open")), message);
    assert_eq!(ResearchAlert::from_notice(&alert.to_notice()), Some(alert));
    assert_eq!(item.changes(), None);
}

#[tokio::test]
async fn test_quiet_tracker_run_alerts_only_with_notify_always() {
    let item = Item::new();
    let counts = "0 added, 0 changed, 0 removed, 5 not confirmed";
    let path = item.newsletter("2026-12-22", counts);
    let before = item.before(ResearchKind::Track).await;
    assert_eq!(before.alert(Some(&path), None, false).await, Ok(None));
    let before = item.before(ResearchKind::Track).await;
    let alert = before.alert(Some(&path), None, true).await;
    let alert = alert.expect("read").expect("an alert");
    assert_eq!(alert.summary.as_deref(), Some(counts));
    assert_eq!(alert.changes_path, Some(path));
    assert_eq!(item.changes(), None);
}

/// The first run writes no newsletter, and one that lies there is not its own.
#[tokio::test]
async fn test_first_tracker_run_alerts_only_with_notify_always() {
    const HEADLINE: Option<&str> = Some("Now tracking 12 items");
    let item = Item::new();
    let report = item.write("RESEARCH-2026-12-22.md", "# Items\n");
    item.newsletter(
        "2026-12-01",
        "9 added, 0 changed, 0 removed, 0 not confirmed",
    );
    let before = item.before(ResearchKind::Track).await;
    assert_eq!(before.alert(None, HEADLINE, false).await, Ok(None));
    let before = item.before(ResearchKind::Track).await;
    let alert = before.alert(None, HEADLINE, true).await;
    let alert = alert.expect("read").expect("an alert");
    assert_eq!(alert.changes_path, Some(report));
    assert_eq!(
        alert.message(Path::new("/open")),
        "Scheduled update of ai-tools: Now tracking 12 items"
    );
}

/// The second run of a day replaces the file it is compared with.
#[tokio::test]
async fn test_comparison_schedule_alerts_on_the_table_and_ranking() {
    let item = Item::new();
    item.comparison("26,000 GBP", [8, 6]);
    let before = item.before(ResearchKind::Compare).await;
    let path = item.comparison("27,000 GBP", [6, 8]);
    let alert = before.alert(Some(&path), None, false).await;
    let alert = alert.expect("read").expect("an alert");
    assert_eq!((alert.changed, &alert.summary), (2, &None));
    assert!(file_name(&alert.changes_path.expect("a path")).starts_with("CHANGES-"));
    let text = item.changes().expect("written");
    assert!(text.contains("from 26,000 GBP to 27,000 GBP"), "{text}");
    assert!(text.contains("- **now**: Kia Niro, Ford Puma"), "{text}");
}

#[tokio::test]
async fn test_comparison_schedule_is_quiet_when_only_a_score_changed() {
    let item = Item::new();
    item.comparison("26,000 GBP", [8, 6]);
    let before = item.before(ResearchKind::Compare).await;
    let path = item.comparison("26000 GBP", [9, 5]);
    assert_eq!(before.alert(Some(&path), None, false).await, Ok(None));
    assert_eq!(item.changes(), None);
    let before = item.before(ResearchKind::Compare).await;
    let alert = before.alert(Some(&path), None, true).await;
    assert_eq!(alert.expect("read").expect("an alert").changed, 0);
    let text = item.changes().expect("written");
    assert!(text.contains("No value, alternative or ranking changed."));
}

/// Not knowing what changed is not the same as no change.
#[tokio::test]
async fn test_unreadable_last_comparison_is_told() {
    let item = Item::new();
    item.write("COMPARISON-2026-12-21.json", "{");
    let before = item.before(ResearchKind::Compare).await;
    let path = item.comparison("26,000 GBP", [8, 6]);
    let alert = before.alert(Some(&path), None, false).await;
    let alert = alert.expect("read").expect("an alert");
    let message = alert.message(Path::new("/open"));
    assert!(message.contains("could not be read"), "{message}");
    let text = item.changes().expect("written");
    assert!(text.contains("could not be read"), "{text}");
}

#[tokio::test]
async fn test_report_schedule_still_writes_changes() {
    let item = Item::new();
    let file = "RESEARCH-2026-12-22.md";
    item.write(file, &report(&["Prices fell"]));
    let before = item.before(ResearchKind::Report).await;
    item.write(file, &report(&["Prices fell", "A new vendor entered"]));
    let alert = before.alert(None, None, false).await;
    let alert = alert.expect("read").expect("an alert");
    assert_eq!(
        alert.message(Path::new("/open")),
        "Scheduled update of ai-tools: 1 item changed"
    );
    assert!(file_name(&alert.changes_path.expect("a path")).starts_with("CHANGES-"));
    let text = item.changes().expect("written");
    assert!(text.contains("A new vendor entered"), "{text}");
    let before = item.before(ResearchKind::Report).await;
    assert_eq!(before.alert(None, None, false).await, Ok(None));
}

#[test]
fn test_notice_of_an_older_version_still_decodes() {
    let notice = format!(
        "{RESEARCH_ALERT_PREFIX}{}",
        r#"{"name":"ai-tools","changed":3,"changes_path":null}"#
    );
    let alert = ResearchAlert::from_notice(&notice).expect("decoded");
    assert_eq!(alert.summary, None);
    assert!(
        alert
            .message(Path::new("/open"))
            .ends_with("3 items changed")
    );
}

// ---------------------------------------------------------------------------
// The time span of a tracker and its schedule
// ---------------------------------------------------------------------------

const WEEKLY_TRACKER: &str = "/research create ai-tools \"AI tools\" --type track --age 7d";

#[test]
fn test_schedule_longer_than_the_span_warns() {
    let warning = span_warning(WEEKLY_TRACKER, "monthly").expect("a warning");
    assert!(warning.contains("--age 7d"), "{warning}");
    assert!(warning.contains("30 days between runs"), "{warning}");
    assert!(warning.contains("not searched"), "{warning}");
    for (schedule, shown) in [
        ("every 8d", "8 days"),
        ("from 2030-01-01T09:00:00Z every 14d", "14 days"),
        ("every 180h", "180 hours"),
    ] {
        let warning = span_warning(WEEKLY_TRACKER, schedule).expect(schedule);
        assert!(warning.contains(shown), "{warning}");
    }
}

#[test]
fn test_schedule_within_the_span_or_unknown_does_not_warn() {
    for schedule in [
        "weekly",
        "daily",
        "every 12h",
        "every 7d",
        "from 2030-01-01T09:00:00Z every 7d",
        "at 2030-01-01T09:00:00Z",
        "sometimes",
        "",
    ] {
        assert_eq!(span_warning(WEEKLY_TRACKER, schedule), None, "{schedule}");
    }
    for invocation in [
        "/research create ai-tools \"AI tools\" --type track",
        "/research create ai-tools \"AI tools\" --type compare --age 7d",
        "/research create ai-tools \"AI tools\" --age 7d",
        "not a command",
    ] {
        assert_eq!(span_warning(invocation, "monthly"), None, "{invocation}");
    }
}

/// The Schedule form says the same in words, for every span and schedule that
/// `--age` and the form take.
#[test]
fn test_schedule_form_says_what_a_run_does_not_read() {
    for (age, schedule, runs, reads) in [
        ("7d", "monthly", "monthly", "7 days"),
        ("7d", "every 30d", "monthly", "7 days"),
        ("1d", "weekly", "weekly", "day"),
        ("1d", "every 2d", "every 2 days", "day"),
        ("7d", "every 8d", "every 8 days", "7 days"),
        ("7d", "every 180h", "every 180 hours", "7 days"),
        ("7d", "every 10090min", "every 10090 minutes", "7 days"),
        ("7d", "every 2w", "every 14 days", "7 days"),
        (
            "7d",
            "from 2030-01-01T09:00:00Z every 14d",
            "every 14 days",
            "7 days",
        ),
        ("1m", "every 45d", "every 45 days", "month"),
        ("3m", "every 100d", "every 100 days", "3 months"),
        ("1y", "every 400d", "every 400 days", "year"),
        ("2y", "every 800d", "every 800 days", "2 years"),
    ] {
        let line = format!("/research create ai-tools \"AI tools\" --type track --age {age}");
        assert_eq!(
            form_span_warning(&line, schedule),
            Some(format!("This runs {runs} but reads only the last {reads}.")),
            "{age} {schedule}"
        );
    }
    for schedule in [
        "weekly",
        "daily",
        "every 12h",
        "at 2030-01-01T09:00:00Z",
        "",
    ] {
        assert_eq!(
            form_span_warning(WEEKLY_TRACKER, schedule),
            None,
            "{schedule}"
        );
    }
}

#[test]
fn test_schedule_form_names_the_file_with_the_changes() {
    assert_eq!(changes_file(Some(WEEKLY_TRACKER)), "UPDATE-<edition>.md");
    let report = "/research create ai-tools \"AI tools\"";
    assert_eq!(changes_file(Some(report)), "CHANGES-<date>.md");
    assert_eq!(changes_file(None), "CHANGES-<date>.md");
}

#[tokio::test]
async fn test_schedule_command_warns_and_still_schedules() {
    let (mut app, dir) = app_with_item("ai-tools");
    app.session.session_id = Some("s1".to_string());
    let report = format!(
        "---\nname: ai-tools\ntitle: AI tools\ntopic: AI tools\nstatus: complete\n\
         created: 2026-12-22T09:00:00Z\nmodified: 2026-12-22T09:00:00Z\n\
         invocation: {WEEKLY_TRACKER:?}\n---\n\n## Items\n"
    );
    let path = dir.path().join("research/ai-tools/RESEARCH-2026-12-22.md");
    std::fs::write(path, report).expect("report");
    let said = |app: &codemason_app_core::app::App| format!("{:?}", app.session.messages);

    app.execute_slash_command("/research schedule ai-tools weekly")
        .await;
    assert!(!said(&app).contains("Warning"), "{}", said(&app));
    app.execute_slash_command("/research schedule ai-tools monthly")
        .await;
    let text = said(&app);
    assert!(
        text.contains("**Warning:** `--age 7d` is shorter"),
        "{text}"
    );
    let row = app.storage.app_job("research-ai-tools");
    assert_eq!(row.expect("read").expect("stored").schedule, "every 30d");
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}

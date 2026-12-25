//! A report's depth sets its web limits, and `--age` is one window per run.

use chrono::{DateTime, TimeZone, Utc};
use codemason_config::Config;
use codemason_research::{
    AgeSpan, AgeWindow, ResearchKind, ResearchRunRequest, SessionConfig, Tier,
    build_session_config, parse_report,
};

#[path = "support/recording_web.rs"]
mod recording_web;
use recording_web::{Ran, Setup, run_config};

/// Queries the test decomposer offers: more than any shallow run may search.
const OFFERED: usize = 20;

fn request(depth: Option<&str>) -> ResearchRunRequest {
    let mut req = ResearchRunRequest::new("recorded", "alpha widgets");
    req.depth = depth.map(String::from);
    req
}

fn config_for(req: &ResearchRunRequest) -> SessionConfig {
    build_session_config(req, None)
}

async fn run_request(req: &ResearchRunRequest, setup: Setup) -> Ran {
    run_config(config_for(req), setup).await
}

async fn run_at(depth: &str) -> Ran {
    let setup = Setup {
        queries: Some(OFFERED),
        ..Setup::default()
    };
    run_request(&request(Some(depth)), setup).await
}

fn assert_within_shallow_caps(ran: &Ran) {
    assert!(ran.searched.len() <= 5, "searched {:?}", ran.searched);
    assert!(
        ran.fetched.len() <= 15,
        "fetched {} pages",
        ran.fetched.len()
    );
    assert!(ran.searched.iter().all(|q| ran.fetches_for(q) <= 3));
}

#[tokio::test]
async fn test_shallow_fetches_fewer_pages_than_standard() {
    let shallow = run_at("shallow").await;
    let standard = run_at("standard").await;
    assert_within_shallow_caps(&shallow);
    assert!(shallow.fetched.len() < standard.fetched.len());
    // 20 in the main sweep, plus gap-fill.
    assert!(standard.searched.len() >= 20);
}

/// A typed `--tier full` adds gap-fill, which must stay inside the run's caps
/// whether or not the main sweep used them all.
#[tokio::test]
async fn test_shallow_caps_hold_over_follow_up_passes() {
    for tier in ["full", "dissertation"] {
        for offered in [2, OFFERED] {
            let mut req = request(Some("shallow"));
            req.tier = Some(tier.into());
            let setup = Setup {
                queries: Some(offered),
                ..Setup::default()
            };
            let ran = run_request(&req, setup).await;
            assert_within_shallow_caps(&ran);
            // With room left under the cap, a follow-up pass does search.
            assert_eq!(ran.searched.len() > offered, offered == 2, "{tier}");
        }
    }
}

#[test]
fn test_no_depth_equals_standard_equals_the_old_default() {
    for depth in [None, Some("standard")] {
        let config = config_for(&request(depth));
        assert_eq!(config.engine.tier, Tier::Full);
        assert_eq!(config.web.web_phase_timeout_secs, Some(180));
        assert_eq!(config.web.max_queries, 20);
        assert_eq!(config.web.pages_per_query, None);
        assert_eq!(config.web.max_web_results, 0);
        assert_eq!(config.analysis.max_findings, 20);
    }
}

#[test]
fn test_deep_changes_only_the_web_time() {
    let config = config_for(&request(Some("deep")));
    assert_eq!(config.engine.tier, Tier::Full);
    assert_eq!(config.web.web_phase_timeout_secs, Some(600));
    assert_eq!(config.web.max_queries, 20);
    assert_eq!(config.web.pages_per_query, None);
    assert_eq!(config.analysis.max_findings, 20);
}

#[test]
fn test_typed_flag_beats_config_beats_table() {
    let mut app = Config::default();
    for depth in ["shallow", "deep"] {
        let table = if depth == "shallow" { 60 } else { 600 };
        let mut req = request(Some(depth));
        let web_time = |req: &ResearchRunRequest, app: &Config| {
            build_session_config(req, Some(app))
                .web
                .web_phase_timeout_secs
        };
        app.research.limits.web_phase_timeout_secs = None;
        assert_eq!(web_time(&req, &app), Some(table));
        app.research.limits.web_phase_timeout_secs = Some(90);
        assert_eq!(web_time(&req, &app), Some(90));
        req.web_phase_timeout_secs = Some(0);
        assert_eq!(web_time(&req, &app), Some(0));
    }
}

#[test]
fn test_shallow_takes_the_smaller_query_and_finding_cap() {
    let caps = |queries, findings, req: &ResearchRunRequest| {
        let mut app = Config::default();
        app.research.max_queries = queries;
        app.research.max_findings = findings;
        let config = build_session_config(req, Some(&app));
        (config.web.max_queries, config.analysis.max_findings)
    };
    let shallow = request(Some("shallow"));
    assert_eq!(caps(20, 20, &shallow), (5, 8));
    assert_eq!(caps(2, 3, &shallow), (2, 3));
    assert_eq!(caps(0, 0, &shallow), (5, 8));
    assert_eq!(caps(30, 30, &request(Some("standard"))), (30, 30));
    assert_eq!(caps(30, 30, &request(Some("deep"))), (30, 30));

    let mut typed = shallow;
    typed.max_queries = Some(12);
    typed.max_findings = Some(0);
    assert_eq!(caps(2, 3, &typed), (12, 0));
}

#[test]
fn test_explicit_tier_survives_shallow() {
    assert_eq!(
        config_for(&request(Some("shallow"))).engine.tier,
        Tier::Light
    );
    let mut req = request(Some("shallow"));
    req.tier = Some("full".into());
    assert_eq!(config_for(&req).engine.tier, Tier::Full);
}

#[test]
fn test_supervisor_mode_ignores_the_table() {
    for mode in ["supervisor", "competitive"] {
        let mut req = request(Some("shallow"));
        req.mode = Some(mode.into());
        let config = config_for(&req);
        assert_eq!(config.engine.tier, Tier::Full);
        assert_eq!(config.web.web_phase_timeout_secs, Some(180));
        assert_eq!(config.web.max_queries, 20);
        assert_eq!(config.web.pages_per_query, None);
        assert_eq!(config.analysis.max_findings, 20);
    }
}

#[test]
fn test_other_types_ignore_the_table() {
    // Each has a web time of its own: 90 and 120 seconds when shallow.
    for (kind, web_secs) in [(ResearchKind::Track, 90), (ResearchKind::Compare, 120)] {
        let mut req = request(Some("shallow"));
        req.recipe.kind = kind;
        let config = config_for(&req);
        assert_eq!(config.web.pages_per_query, None);
        assert_eq!(config.web.web_phase_timeout_secs, Some(web_secs));
    }
}

#[test]
fn test_a_comparison_takes_its_web_time_from_flag_config_then_table() {
    let request = |depth| {
        let mut req = request(depth);
        req.recipe.kind = ResearchKind::Compare;
        req
    };
    let secs = |req: &ResearchRunRequest, app: Option<&Config>| {
        build_session_config(req, app).web.web_phase_timeout_secs
    };
    assert_eq!(secs(&request(None), None), Some(300));
    assert_eq!(secs(&request(Some("standard")), None), Some(300));
    assert_eq!(secs(&request(Some("deep")), None), Some(900));

    let mut app = Config::default();
    app.research.limits.web_phase_timeout_secs = Some(90);
    let mut req = request(Some("deep"));
    assert_eq!(secs(&req, Some(&app)), Some(90));
    req.web_phase_timeout_secs = Some(45);
    assert_eq!(secs(&req, Some(&app)), Some(45));
}

#[test]
fn test_a_tracker_takes_its_web_time_from_flag_config_then_table() {
    let mut req = request(Some("deep"));
    req.recipe.kind = ResearchKind::Track;
    let secs = |req: &ResearchRunRequest, app: Option<&Config>| {
        build_session_config(req, app).web.web_phase_timeout_secs
    };
    assert_eq!(secs(&req, None), Some(720));

    let mut app = Config::default();
    app.research.limits.web_phase_timeout_secs = Some(100);
    assert_eq!(secs(&req, Some(&app)), Some(100));
    req.web_phase_timeout_secs = Some(45);
    assert_eq!(secs(&req, Some(&app)), Some(45));
}

#[tokio::test]
async fn test_deep_runs_more_than_one_search_round() {
    let deep = run_at("deep").await;
    assert!(deep.iterations > 1, "{} iteration(s)", deep.iterations);
}

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2021, 1, 1, 12, 0, 0).unwrap()
}

/// `--age 6m` counted back from [`start`].
const CUTOFF_HINT: &str = "after:2020-07-05";

fn aged_request(depth: Option<&str>) -> ResearchRunRequest {
    let mut req = request(depth);
    req.max_age = Some(AgeSpan::parse("6m").unwrap());
    req
}

#[test]
fn test_window_describes_its_dates() {
    let window = AgeWindow {
        span: AgeSpan::parse("6m").unwrap(),
        now: Utc.with_ymd_and_hms(2026, 12, 22, 0, 0, 0).unwrap(),
    };
    assert_eq!(window.cutoff_date(), "2026-06-25");
    assert_eq!(
        window.describe(),
        "Sources published from 2026-06-25 to 2026-12-22 (`--age 6m`)."
    );
}

/// The run starts in 2021, so a pass that read the clock would date its
/// queries differently and reject these pages.
#[tokio::test]
async fn test_every_pass_of_a_run_uses_one_cutoff() {
    let mut dissertation = aged_request(None);
    dissertation.tier = Some("dissertation".into());
    let mut supervisor = aged_request(None);
    supervisor.mode = Some("supervisor".into());
    for req in [dissertation, aged_request(Some("deep")), supervisor] {
        let setup = Setup {
            queries: Some(2),
            published_at: Some(start() - chrono::Duration::days(30)),
            now: Some(start()),
        };
        let ran = run_request(&req, setup).await;
        assert_ne!(ran.searched, Vec::<String>::new());
        assert!(
            ran.searched.iter().all(|q| q.ends_with(CUTOFF_HINT)),
            "{:?}",
            ran.searched
        );
        assert!(!ran.outcome.sources.is_empty(), "{:?}", ran.fetched);
        assert_eq!(ran.outcome.outside_window, 0);
    }
}

/// Every page read is outside the window, so the count must equal the pages
/// read over every pass. The named query is one only a later pass makes.
#[tokio::test]
async fn test_pages_outside_the_window_are_counted() {
    let mut dissertation = aged_request(None);
    dissertation.tier = Some("dissertation".into());
    let mut supervisor = aged_request(None);
    supervisor.mode = Some("supervisor".into());
    let mut competitive = aged_request(None);
    competitive.mode = Some("competitive".into());
    let cases = [
        // The chapter pass.
        (dissertation, "overview and background"),
        // A follow-up round, asked because the first one kept nothing.
        (aged_request(Some("deep")), "No direct source found"),
        (supervisor, ""),
        (competitive, ""),
    ];
    for (req, later) in cases {
        for published_at in [None, Some(start() - chrono::Duration::days(400))] {
            let setup = Setup {
                published_at,
                now: Some(start()),
                ..Setup::default()
            };
            let ran = run_request(&req, setup).await;
            assert!(
                ran.searched.iter().any(|q| q.contains(later)),
                "no later pass: {:?}",
                ran.searched
            );
            assert_ne!(ran.fetched, Vec::<String>::new());
            assert_eq!(ran.outcome.outside_window, ran.fetched.len(), "{later}");
        }
    }
}

/// `--from-url` seeds are pages the user named, not searches, so they leave
/// the search allowance to the follow-up passes.
#[tokio::test]
async fn test_seeds_do_not_use_up_the_shallow_search_limit() {
    let mut req = request(Some("shallow"));
    req.tier = Some("full".into());
    req.from_urls = (0..5)
        .map(|i| format!("https://example.com/seed/{i}"))
        .collect();
    let setup = Setup {
        queries: Some(2),
        ..Setup::default()
    };
    let ran = run_request(&req, setup).await;
    assert!(
        ran.searched.len() > 2 && ran.searched.len() <= 5,
        "gap-fill did not search: {:?}",
        ran.searched
    );
}

#[tokio::test]
async fn test_report_states_its_time_span() {
    let line = "## Topic\n\nalpha widgets\n\n\
                Sources published from 2020-07-05 to 2021-01-01 (`--age 6m`).\n\n";
    for format in ["report", "newsletter", "comparison-table", "imrad"] {
        let mut req = aged_request(None);
        req.output_format = Some(format.into());
        let setup = Setup {
            now: Some(start()),
            ..Setup::default()
        };
        let ran = run_request(&req, setup).await;
        let text = &ran.outcome.document.content;
        let expected = if format == "imrad" {
            line.replace("## Topic", "## Introduction")
        } else {
            line.to_string()
        };
        assert!(text.contains(&expected), "{format}:\n{text}");
        assert_eq!(ran.stored_topic, "alpha widgets");
        if format == "report" {
            let parsed = parse_report(text).expect("report parses");
            assert!(
                !parsed.warnings.iter().any(|w| w.contains("Topic")),
                "{:?}",
                parsed.warnings
            );
        }
    }
}

#[tokio::test]
async fn test_no_age_writes_no_time_span_line() {
    let ran = run_request(&request(None), Setup::default()).await;
    let text = &ran.outcome.document.content;
    assert!(!text.contains("Sources published from"), "{text}");
}

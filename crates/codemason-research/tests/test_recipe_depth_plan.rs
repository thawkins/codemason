//! Tests for the research types and the table of depth limits.

use codemason_config::Config;
use codemason_research::{
    Bounds, Depth, MAX_ALTERNATIVES, RecipeOptions, ResearchKind, ResearchRunRequest, Tier,
    build_session_config, compare_plan, cost_line as run_cost_line, report_plan, stated_count,
    track_plan,
};

/// The request of a `kind` run at `depth` on `topic`, naming `alternatives`.
fn request(
    kind: ResearchKind,
    depth: Depth,
    topic: &str,
    alternatives: &[&str],
) -> ResearchRunRequest {
    ResearchRunRequest {
        topic: topic.to_string(),
        depth: Some(depth.as_str().to_string()),
        recipe: RecipeOptions {
            kind,
            alternatives: alternatives.iter().map(ToString::to_string).collect(),
            ..RecipeOptions::default()
        },
        ..ResearchRunRequest::default()
    }
}

/// What the run of [`request`] says it can cost under `config`.
fn configured(request: &ResearchRunRequest, config: &Config) -> String {
    run_cost_line(&build_session_config(request, Some(config)))
}

/// What a run says it can cost under the default configuration.
fn cost_line(kind: ResearchKind, depth: Depth, topic: &str) -> String {
    configured(&request(kind, depth, topic, &[]), &Config::default())
}

#[test]
fn test_compare_bounds_match_the_spec() {
    for (depth, n, searches, pages) in [
        (Depth::Shallow, 3, 8, 18),
        (Depth::Standard, 5, 23, 52),
        (Depth::Deep, 8, 53, 148),
    ] {
        let plan = compare_plan(depth);
        assert_eq!(plan.alternatives, n);
        assert_eq!(plan.bounds(n), Bounds { searches, pages });
    }
}

#[test]
fn test_compare_plan_values() {
    for (depth, row) in [
        (Depth::Shallow, [3, 5, 2, 3, 2, 2, 0, 120]),
        (Depth::Standard, [5, 8, 3, 4, 3, 2, 1, 300]),
        (Depth::Deep, [8, 12, 5, 4, 4, 3, 2, 900]),
    ] {
        let p = compare_plan(depth);
        let got = [
            p.alternatives,
            p.properties,
            p.discovery_queries,
            p.discovery_pages,
            p.queries_per_alternative,
            p.pages_per_query,
            p.gap_rounds,
            usize::try_from(p.web_secs).unwrap(),
        ];
        assert_eq!(got, row, "{}", depth.as_str());
    }
}

#[test]
fn test_standard_report_is_todays_default() {
    let plan = report_plan(Depth::Standard);
    assert_eq!(
        (plan.tier, plan.max_queries, plan.pages_per_query),
        (Tier::Full, 20, None)
    );
    assert_eq!((plan.max_findings, plan.web_secs), (20, 180));
}

#[test]
fn test_report_shallow_and_deep_values() {
    let shallow = report_plan(Depth::Shallow);
    assert_eq!(
        (shallow.tier, shallow.max_queries, shallow.pages_per_query),
        (Tier::Light, 5, Some(3))
    );
    assert_eq!((shallow.max_findings, shallow.web_secs), (8, 60));
    let deep = report_plan(Depth::Deep);
    assert_eq!(
        (deep.tier, deep.max_queries, deep.pages_per_query),
        (Tier::Full, 20, None)
    );
    assert_eq!((deep.max_findings, deep.web_secs), (20, 600));
    // The "up to 5" rounds of follow-up questions belong to the engine.
    assert_eq!(Depth::Deep.engine_config(None, true).max_iterations, 5);
}

#[test]
fn test_track_plan_values() {
    for (depth, row, searches, pages) in [
        (Depth::Shallow, [5, 3, 15, 10, 0, 90], 5, 25),
        (Depth::Standard, [12, 3, 30, 20, 1, 240], 32, 76),
        (Depth::Deep, [20, 4, 60, 40, 2, 720], 100, 200),
    ] {
        let p = track_plan(depth);
        let got = [
            p.queries,
            p.pages_per_query,
            p.max_items,
            p.max_rechecks,
            p.recheck_searches,
            usize::try_from(p.web_secs).unwrap(),
        ];
        assert_eq!(got, row, "{}", depth.as_str());
        assert_eq!(p.bounds(), Bounds { searches, pages });
    }
}

#[test]
fn test_stated_count_reads_the_number_wanted() {
    assert_eq!(
        stated_count("compare the top 5 small SUV vehicles in the uk"),
        Some(5)
    );
    assert_eq!(stated_count("compare the 3 best vector databases"), Some(3));
    assert_eq!(stated_count("5 best laptops"), Some(5));
    assert_eq!(stated_count("The BEST 3, please"), Some(3));
    assert_eq!(stated_count("compare the top 40 phones"), Some(12));
    assert_eq!(stated_count("top-10 laptops"), Some(10));
    assert_eq!(stated_count("the Top-3 phones"), Some(3));
    assert_eq!(MAX_ALTERNATIVES, 12);
}

#[test]
fn test_stated_count_ignores_other_numbers() {
    for topic in [
        "best phones of 2026",
        "best 2026 phones",
        "compare iPhone 15 and Pixel 9",
        "iPhone 15 best features",
        "best laptop under 500",
        "best $500 laptops",
        "best 4k TVs",
        "best 5.5 inch phones",
        "top 0 phones",
        "best five phones",
        "best 5-inch phones",
        "top-5-rated phones",
        "laptop-10 reviews",
        "compare 911 and Cayman",
        "compare the 500 and the Mini",
        "compare 12 V batteries",
        "",
    ] {
        assert_eq!(stated_count(topic), None, "{topic}");
    }
}

#[test]
fn test_cost_line_uses_the_stated_count() {
    for (topic, line) in [
        (
            "top 5 small SUVs",
            "For 5 alternatives: up to 23 searches and 52 pages. Web search stops at 5 min.",
        ),
        // 3 alternatives: 3 + 9 + 3 searches and 12 + 18 + 6 pages.
        (
            "top 3 small SUVs",
            "For 3 alternatives: up to 15 searches and 36 pages. Web search stops at 5 min.",
        ),
        (
            "top-10 laptops",
            "For 10 alternatives: up to 43 searches and 92 pages. Web search stops at 5 min.",
        ),
        // It takes two to compare, so the run raises a 1.
        (
            "top 1 small SUV",
            "For 2 alternatives: up to 11 searches and 28 pages. Web search stops at 5 min.",
        ),
    ] {
        assert_eq!(
            cost_line(ResearchKind::Compare, Depth::Standard, topic),
            line,
            "{topic}"
        );
    }
}

/// The line does not guess what other numbers and lists in the topic mean: it
/// says how many alternatives it counts, which is the depth's own number.
#[test]
fn test_cost_line_counts_the_depths_alternatives_when_no_number_is_stated() {
    for topic in [
        "small SUVs",
        "What are the UK's 10 best-selling small SUVs",
        "Which 10 small SUVs",
        "recommend 10 laptops",
        "compare 911 and Cayman",
        "compare the 500 and the Mini",
        "compare 12 V batteries",
        "Ford Puma, Nissan Juke, Kia Stonic and Seat Arona",
    ] {
        assert_eq!(
            cost_line(ResearchKind::Compare, Depth::Shallow, topic),
            "For 3 alternatives: up to 8 searches and 18 pages. Web search stops at 2 min.",
            "{topic}"
        );
    }
    assert_eq!(
        cost_line(ResearchKind::Compare, Depth::Deep, "small SUVs"),
        "For 8 alternatives: up to 53 searches and 148 pages. Web search stops at 15 min."
    );
}

#[test]
fn test_cost_line_for_report_and_track() {
    for (depth, line) in [
        (
            Depth::Shallow,
            "Up to 5 searches and 15 pages. Web search stops at 1 min.",
        ),
        (
            Depth::Standard,
            "Up to 20 searches and 5 follow-up searches; reads every relevant page. \
             Web search stops at 3 min.",
        ),
        (
            Depth::Deep,
            "Up to 5 rounds of searches and 5 follow-up searches; reads every relevant page. \
             Web search stops at 10 min.",
        ),
    ] {
        assert_eq!(cost_line(ResearchKind::Report, depth, "top 5 SUVs"), line);
    }
    assert_eq!(
        cost_line(ResearchKind::Track, Depth::Shallow, "SUV news"),
        "Up to 5 searches and 25 pages. Web search stops at 1.5 min."
    );
}

/// Options named by hand are all compared, so they count when they are more
/// than the topic or the depth says; the same name twice is one option.
#[test]
fn test_cost_line_counts_the_named_alternatives() {
    let names = ["Ford Puma", "Nissan Juke", "Kia Stonic", "Seat Arona"];
    let line = |topic: &str, names: &[&str]| {
        let request = request(ResearchKind::Compare, Depth::Shallow, topic, names);
        configured(&request, &Config::default())
    };
    // 4 alternatives: 2 + 8 searches and 6 + 16 pages.
    let four = "For 4 alternatives: up to 10 searches and 22 pages. Web search stops at 2 min.";
    let three = "For 3 alternatives: up to 8 searches and 18 pages. Web search stops at 2 min.";
    assert_eq!(line("small SUVs", &names), four);
    assert_eq!(line("top 3 small SUVs", &names), four);
    assert_eq!(line("small SUVs", &names[..2]), three);
    let twice = ["Ford Puma", "ford puma", "Nissan Juke", "Kia Stonic"];
    assert_eq!(line("small SUVs", &twice), three);
    // More than the topic asks for never lowers the number it asks for.
    assert_eq!(
        line("top 5 small SUVs", &names),
        "For 5 alternatives: up to 12 searches and 26 pages. Web search stops at 2 min."
    );
}

/// The line uses the limits the run uses: those of the configuration.
#[test]
fn test_cost_line_uses_the_configured_limits() {
    let mut config = Config::default();
    config.research.limits.web_phase_timeout_secs = Some(420);
    let compare = request(ResearchKind::Compare, Depth::Standard, "small SUVs", &[]);
    assert_eq!(
        configured(&compare, &config),
        "For 5 alternatives: up to 23 searches and 52 pages. Web search stops at 7 min."
    );
    config.research.limits.web_phase_timeout_secs = Some(100);
    config.research.limits.max_search_calls = Some(4);
    assert_eq!(
        configured(&compare, &config),
        "For 5 alternatives: up to 4 searches and 16 pages. Web search stops at 100 s."
    );
    // 4 searches with 3 pages each, and the 20 pages of the re-checks.
    let track = request(ResearchKind::Track, Depth::Standard, "SUV news", &[]);
    assert_eq!(
        configured(&track, &config),
        "Up to 4 searches and 32 pages. Web search stops at 100 s."
    );

    let mut config = Config::default();
    config.research.max_queries = 40;
    let report = |depth| request(ResearchKind::Report, depth, "SUVs", &[]);
    assert_eq!(
        configured(&report(Depth::Standard), &config),
        "Up to 40 searches and 5 follow-up searches; reads every relevant page. \
         Web search stops at 3 min."
    );
    config.research.max_queries = 3;
    assert_eq!(
        configured(&report(Depth::Shallow), &config),
        "Up to 3 searches and 9 pages. Web search stops at 1 min."
    );
    config.research.max_queries = 0;
    config.research.limits.web_phase_timeout_secs = Some(0);
    assert_eq!(
        configured(&report(Depth::Standard), &config),
        "No limit on searches; reads every relevant page. Web search has no time limit."
    );
    config.research.limits.max_search_calls = Some(1);
    assert_eq!(
        configured(&report(Depth::Standard), &config),
        "Up to 1 search; reads every relevant page. Web search has no time limit."
    );
    assert_eq!(
        configured(&report(Depth::Deep), &config),
        "Up to 1 search in rounds; reads every relevant page. Web search has no time limit."
    );
    // The follow-ups draw on what the main searches left of the limit.
    config.research.max_queries = 20;
    config.research.limits.max_search_calls = Some(22);
    assert_eq!(
        configured(&report(Depth::Standard), &config),
        "Up to 20 searches and 2 follow-up searches; reads every relevant page. \
         Web search has no time limit."
    );
    config.research.limits.max_search_calls = Some(20);
    assert_eq!(
        configured(&report(Depth::Standard), &config),
        "Up to 20 searches; reads every relevant page. Web search has no time limit."
    );
}

#[test]
fn test_research_kind_names_round_trip() {
    for kind in [
        ResearchKind::Report,
        ResearchKind::Compare,
        ResearchKind::Track,
    ] {
        assert_eq!(ResearchKind::parse(kind.as_str()), Some(kind));
        assert_eq!(
            serde_json::to_string(&kind).unwrap(),
            format!("\"{}\"", kind.as_str())
        );
    }
    assert_eq!(ResearchKind::parse("Compare"), Some(ResearchKind::Compare));
    assert_eq!(ResearchKind::parse("news"), None);
    assert_eq!(RecipeOptions::default().kind, ResearchKind::Report);
}

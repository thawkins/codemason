//! Tests for the research types and the table of depth limits.

use codemason_research::{
    Bounds, Depth, MAX_ALTERNATIVES, RecipeOptions, ResearchKind, Tier, compare_plan, cost_line,
    report_plan, stated_count, track_plan,
};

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
        "",
    ] {
        assert_eq!(stated_count(topic), None, "{topic}");
    }
}

#[test]
fn test_cost_line_uses_the_stated_count() {
    assert_eq!(
        cost_line(ResearchKind::Compare, Depth::Standard, "top 5 small SUVs"),
        "Up to 23 searches and 52 pages. Web search stops at 5 min."
    );
    // 3 alternatives: 3 + 9 + 3 searches and 12 + 18 + 6 pages.
    assert_eq!(
        cost_line(ResearchKind::Compare, Depth::Standard, "top 3 small SUVs"),
        "Up to 15 searches and 36 pages. Web search stops at 5 min."
    );
    assert_eq!(
        cost_line(ResearchKind::Compare, Depth::Deep, "small SUVs"),
        "Up to 53 searches and 148 pages. Web search stops at 15 min."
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
            "Up to 20 searches; reads every relevant page. Web search stops at 3 min.",
        ),
        (
            Depth::Deep,
            "Rounds of follow-up searches; reads every relevant page. Web search stops at 10 min.",
        ),
    ] {
        assert_eq!(cost_line(ResearchKind::Report, depth, "top 5 SUVs"), line);
    }
    assert_eq!(
        cost_line(ResearchKind::Track, Depth::Shallow, "SUV news"),
        "Up to 5 searches and 25 pages. Web search stops at 1.5 min."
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

//! `Finding N` in the text of an analysis follows the findings when they are
//! put in another order, dropped, or joined with those of another part.

use codemason_research::analysis::merge_chunk_results;
use codemason_research::{AnalysisResult, CrossReference, Source, cap_findings_to_limit};
use serde_json::json;

/// A finding with `text` and the dependency paragraph `depends`.
fn finding(text: &str, depends: &str) -> String {
    format!(
        "**Observation:** {text}\n\n**Cross-reference / Dependencies:** {depends}\n\n\
         **Implication:** Plan for it."
    )
}

/// The first of `count` findings after a cap to `kept`, the order unchanged.
fn first_of(count: usize, kept: usize, text: &str, depends: &str) -> (String, String) {
    let mut findings = vec![finding(text, depends)];
    findings.resize(count, finding("Other.", "No direct dependencies."));
    let capped = cap_findings_to_limit(findings, kept, &[]);
    assert_eq!(capped.len(), kept);
    let rest = capped[0].strip_prefix("**Observation:** ").unwrap();
    let (text, rest) = rest
        .split_once("\n\n**Cross-reference / Dependencies:** ")
        .unwrap();
    let depends = rest.strip_suffix("\n\n**Implication:** Plan for it.");
    (text.to_string(), depends.unwrap().to_string())
}

fn check_all(cases: &[(&str, &str)], shown: impl Fn(&str) -> String) {
    let mut failures = Vec::new();
    for (before, after) in cases {
        let got = shown(before);
        if got != *after {
            failures.push(format!("{before:?}\n  gives {got:?}\n  not   {after:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Of 20 findings the first 8 are kept.
#[test]
fn test_a_dependency_on_a_dropped_finding_has_no_number() {
    let cases = [
        (
            "Builds on Finding 2; prerequisite to Finding 18 (installer capacity) and Finding 9 \
             (Scottish delivery model).",
            "Builds on Finding 2; prerequisite to installer capacity and Scottish delivery model.",
        ),
        ("Builds on Finding 19.", "No direct dependencies."),
        (
            "See Finding 12; builds on Finding 3.",
            "Builds on Finding 3.",
        ),
        (
            "Builds on Finding 3; see Finding 12.",
            "Builds on Finding 3.",
        ),
        (
            "Builds on Findings 2, 3 and 12.",
            "Builds on Finding 2 and Finding 3.",
        ),
        ("Relates to Finding 2, Finding 30.", "Relates to Finding 2."),
        // Itself.
        (
            "Builds on Finding 1 (base grant rates).",
            "No direct dependencies.",
        ),
        (
            "Builds on Finding 1; relates to Finding 2.",
            "Relates to Finding 2.",
        ),
        // As it was.
        ("No direct dependencies.", "No direct dependencies."),
        (
            "Builds on Findings 2-4 (rates).",
            "Builds on Findings 2-4 (rates).",
        ),
    ];
    check_all(&cases, |depends| first_of(20, 8, "Text.", depends).1);
}

#[test]
fn test_a_dropped_finding_in_a_sentence_keeps_the_words_around_it() {
    let cases = [
        ("Rates fell (Finding 19) in May.", "Rates fell in May."),
        (
            "Finding 12 (the loan scheme) shows it.",
            "The loan scheme shows it.",
        ),
        (
            "As Finding 12 shows, it fell.",
            "As an omitted finding shows, it fell.",
        ),
        (
            "It contradicts Finding 2 and Finding 12.",
            "It contradicts Finding 2 and an omitted finding.",
        ),
        (
            "Unlike Finding 1, it fell.",
            "Unlike this finding, it fell.",
        ),
        (
            "It rests on Finding 2 [#12].",
            "It rests on Finding 2 [#12].",
        ),
    ];
    check_all(&cases, |text| {
        first_of(20, 8, text, "No direct dependencies.").0
    });
}

/// Any word can follow the number, also where a sentence starts.
#[test]
fn test_a_finding_that_starts_a_sentence_is_renumbered_before_any_word() {
    let cases = [
        (
            "Finding 12 directly contradicts this.",
            "An omitted finding directly contradicts this.",
        ),
        (
            "Finding 12 details the loan scheme.",
            "An omitted finding details the loan scheme.",
        ),
        (
            "It fell. Finding 12 therefore carries weight.",
            "It fell. An omitted finding therefore carries weight.",
        ),
        (
            "It fell (Finding 12 traces why); Finding 2 sharpens it.",
            "It fell (An omitted finding traces why); Finding 2 sharpens it.",
        ),
    ];
    check_all(&cases, |text| {
        first_of(20, 8, text, "No direct dependencies.").0
    });
}

#[test]
fn test_numbers_that_name_no_finding_stay() {
    for text in [
        "Finding 13 suppliers took a year.",
        "Finding 3 suppliers took a year.",
        "Finding 12 new suppliers took a year.",
        "Finding 12 to 14 suppliers took a year.",
        "Finding 12 million homes is hard.",
        "Finding 200 rural volunteers took a year.",
        "It took a year: finding 3 suppliers was hard.",
        "They kept finding 12 errors a day [#12].",
        "Finding 3.5 million homes is hard.",
        "Finding 12% more is rare.",
        "Finding 12-month leases is hard.",
        "The findings of 2024 hold.",
    ] {
        let shown = first_of(20, 8, text, "No direct dependencies.").0;
        assert_eq!(shown, text);
    }
}

#[test]
fn test_numbers_follow_the_order_of_relevance() {
    // The finding that cites the better source comes first.
    let source: Source = serde_json::from_value(json!({
        "source_type": "web",
        "url": "https://a.com",
        "title": "A",
        "captured_at": "2026-12-01T00:00:00Z",
        "body_path": "",
        "relevance": "Very high",
    }))
    .unwrap();
    let findings = vec![
        "1. Weak, see Finding 2.".to_string(),
        "2. **Finding 2:** strong [#1], unlike Finding 1.".to_string(),
    ];
    assert_eq!(
        cap_findings_to_limit(findings, 0, &[source]),
        [
            "1. **Finding 1:** strong [#1], unlike Finding 2.",
            "2. Weak, see Finding 1."
        ]
    );
}

/// In a merge a number belongs to the part it stands in.
#[test]
fn test_a_merge_moves_the_numbers_of_each_part() {
    let part = |name: &str| AnalysisResult {
        summary: format!("{name}: Finding 1 leads."),
        findings: vec![
            format!("1. {name} rates [#1]."),
            format!("2. {name} builds on Finding 1 and Finding 7 (loans)."),
        ],
        top_implications: vec![format!("{name}: act on Findings 1 and 2.")],
        cross_references: vec![CrossReference {
            path: format!("{name}.rs"),
            relevance: "backs Finding 2".into(),
        }],
        open_questions: vec!["Does Finding 2 hold?".into()],
    };
    let merged = merge_chunk_results(&[part("a"), part("b")]);
    assert_eq!(
        merged.findings,
        [
            "1. a rates [#1].",
            "2. a builds on Finding 1 and loans.",
            "3. b rates [#1].",
            "4. b builds on Finding 3 and loans.",
        ]
    );
    assert_eq!(
        merged.summary,
        "a: Finding 1 leads.\n\n---\n\nb: Finding 3 leads."
    );
    assert_eq!(
        merged.top_implications,
        ["a: act on Findings 1 and 2.", "b: act on Findings 3 and 4."]
    );
    let relevance = merged.cross_references.iter().map(|r| &*r.relevance);
    assert!(relevance.eq(["backs Finding 2", "backs Finding 4"]));
    assert_eq!(
        merged.open_questions,
        ["Does Finding 2 hold?", "Does Finding 4 hold?"]
    );
}

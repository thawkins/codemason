//! The report body of a comparison, and what export and the viewer read from
//! it.

use codemason_research::ResearchName;
use codemason_research::export::{Block, markdown_blocks, parse_references, render_html};
use codemason_research::limits::cited_source_indices;
use codemason_research::recipe::compare::{
    BestFor, Cell, CellState, Comparison, ProsCons, Reason, Verdict, render_report, settle,
    verdict_reasons,
};
use codemason_research::recipe::{
    Alternative, Better, Evidence, Property, RecipePlan, ResearchKind,
};

const SECTIONS: [&str; 8] = [
    "Topic",
    "Executive Summary",
    "Ranking",
    "Comparison Table",
    "Alternatives",
    "How the list was chosen",
    "Conflicts and gaps",
    "References Index",
];

fn ev(value: &str, url: &str) -> Evidence {
    let site = url.trim_start_matches("https://");
    Evidence {
        value: value.into(),
        quote: format!("It has {value}."),
        url: url.into(),
        title: format!("About {}", site.replace('/', " ")),
        site: site.split('/').next().unwrap_or_default().into(),
        published: Some("2026-11-02".into()),
    }
}

fn option(name: &str, yours: bool, named_by: &[&str]) -> Alternative {
    Alternative {
        name: name.into(),
        sites: named_by.len(),
        yours,
        named_by: named_by.iter().map(|site| (*site).into()).collect(),
    }
}

fn reason(alternative: usize, text: &str) -> Reason {
    Reason {
        alternative,
        text: text.into(),
    }
}

fn property(name: &str, weight: u8) -> Property {
    Property {
        name: name.into(),
        look_for: name.into(),
        better: Better::Higher,
        weight,
    }
}

/// Two options and two properties, with every state of a cell.
fn sample() -> Comparison {
    Comparison {
        version: 1,
        topic: "top small SUVs in the UK".into(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: "best-selling".into(),
            alternatives: vec![
                option("Ford Puma", false, &["autocar.co.uk", "whatcar.com"]),
                option("Kia Niro", true, &[]),
            ],
            also_seen: vec![option("MG ZS", false, &["b.com"])],
            item_kind: "car".into(),
            properties: vec![property("Price", 3), property("Boot", 1)],
        },
        cells: vec![
            vec![
                settle(vec![
                    ev("26,000 GBP", "https://a.com/1"),
                    ev("27,000 GBP", "https://b.com/1"),
                    ev("26,000 GBP", "https://c.com/1"),
                ]),
                settle(vec![
                    ev("456 l", "https://a.com/1"),
                    ev("456 l", "https://d.com/1"),
                ]),
            ],
            vec![
                settle(vec![ev("29,000 GBP", "https://e.com/1")]),
                settle(vec![]),
            ],
        ],
        scores: vec![vec![Some(8), Some(9)], vec![Some(6), None]],
        verdict: Verdict {
            reasons: vec![reason(0, "The cheaper one [1].")],
            best_for: vec![BestFor {
                need: "low running costs".into(),
                alternative: 1,
            }],
            pros_cons: vec![
                ProsCons {
                    pros: vec!["Large boot [1, 4].".into()],
                    cons: vec!["Firm ride.".into()],
                },
                ProsCons::default(),
            ],
        },
        excluded: vec![option("Nissan Juke", false, &[])],
        notes: vec!["You asked for 20 options.".into()],
        window: Some("Sources published from 2026-06-23 to 2026-12-23 (`--age 6m`).".into()),
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    }
}

/// The text of one `##` section.
fn section<'a>(report: &'a str, heading: &str) -> &'a str {
    let from = report
        .split_once(&format!("## {heading}\n"))
        .unwrap_or_else(|| panic!("no {heading}: {report}"))
        .1;
    from.split_once("\n## ")
        .map_or(from, |(section, _)| section)
}

fn tables(markdown: &str) -> Vec<(Vec<String>, Vec<Vec<String>>)> {
    markdown_blocks(markdown)
        .into_iter()
        .filter_map(|block| match block {
            Block::Table(head, rows) => Some((head, rows)),
            _ => None,
        })
        .collect()
}

fn main_headings(report: &str) -> Vec<String> {
    markdown_blocks(report)
        .into_iter()
        .filter_map(|block| match block {
            Block::Heading(1 | 2, text) => Some(text),
            _ => None,
        })
        .collect()
}

/// Every line of `expected` that `text` does not hold.
fn missing<'a>(text: &str, expected: &[&'a str]) -> Vec<&'a str> {
    let absent = |line: &&&str| !text.contains(**line);
    expected.iter().filter(absent).copied().collect()
}

#[test]
fn test_sections_are_in_spec_order() {
    assert_eq!(main_headings(&render_report(&sample())), SECTIONS);
}

#[test]
fn test_the_table_shows_each_state_with_its_sources() {
    let report = render_report(&sample());
    let (head, rows) = tables(section(&report, "Comparison Table")).remove(0);
    assert_eq!(head, ["Property", "Ford Puma", "Kia Niro"]);
    assert_eq!(
        rows,
        [
            [
                "Price",
                "26,000 GBP [#1] [#2] (others: 27,000 GBP [#3])",
                "29,000 GBP (1 source) [#4]"
            ],
            ["Boot", "456 l [#1] [#5]", "Not found"],
        ]
    );
}

#[test]
fn test_each_section_says_what_it_must() {
    let report = render_report(&sample());
    let rows: [(&str, &[&str]); 6] = [
        (
            "Topic",
            &[
                "top small SUVs in the UK\n\nSources published from 2026-06-23 to 2026-12-23 (`--age 6m`).",
            ],
        ),
        (
            "Executive Summary",
            &[
                "Ford Puma scores highest, with 8.3 out of 10.\n\n- The cheaper one [#1].\n",
                "low running costs: Kia Niro",
            ],
        ),
        (
            "Ranking",
            &[
                "| 1 | Ford Puma | 8.3 | 100% |",
                "| 2 | Kia Niro | 6.0 | 75% |",
            ],
        ),
        (
            "Alternatives",
            &[
                "### Ford Puma",
                "- Large boot [#1] [#4].",
                "- Firm ride.",
                "### Kia Niro",
                "Not found: Boot",
            ],
        ),
        (
            "How the list was chosen",
            &[
                "best-selling",
                "- Ford Puma: 2 sites (autocar.co.uk, whatcar.com)",
                "- Kia Niro: named by you",
                "- MG ZS: 1 site (b.com)",
                "- Nissan Juke",
                "- You asked for 20 options.",
            ],
        ),
        (
            "Conflicts and gaps",
            &[
                "- Ford Puma, Price: 26,000 GBP (a.com [#1], c.com [#2]); 27,000 GBP (b.com [#3])",
                "- Kia Niro: Boot",
            ],
        ),
    ];
    let mut failures = Vec::new();
    for (heading, expected) in rows {
        let text = section(&report, heading);
        for line in missing(text, expected) {
            failures.push(format!("{heading}: {line:?} is not in {text}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}

#[test]
fn test_six_alternatives_split_into_two_tables() {
    let mut comparison = sample();
    comparison.plan.alternatives = (1..=6)
        .map(|n| option(&format!("Car {n}"), true, &[]))
        .collect();
    comparison.cells = (1..=6)
        .map(|n| {
            let cell = |row| settle(vec![ev("5", &format!("https://s{n}.com/{row}"))]);
            vec![cell(1), cell(2)]
        })
        .collect();
    let report = render_report(&comparison);
    let tables = tables(section(&report, "Comparison Table"));
    let heads: Vec<usize> = tables.iter().map(|(head, _)| head.len()).collect();
    assert_eq!(heads, [6, 2]);
    for (_, rows) in &tables {
        let first: Vec<&str> = rows.iter().map(|row| &*row[0]).collect();
        assert_eq!(first, ["Price", "Boot"]);
    }
    // The numbers follow the reading order, table after table.
    assert_eq!(tables[0].1[0][5], "5 (1 source) [#5]");
    assert_eq!(tables[0].1[1][1], "5 (1 source) [#6]");
    assert_eq!(tables[1].1[0][1], "5 (1 source) [#11]");
}

/// Text that tries to be something else than text in Markdown or HTML.
const HOSTILE: &[&str] = &[
    "a | b",
    "a \\| b",
    "a \\",
    "a\n| b | c |\n## Fake\n\ntext",
    "# Heading",
    "a ## References Index",
    "- item",
    "+ item",
    "1. item",
    "12) item",
    "=== x",
    "---",
    ": definition",
    "> quote",
    "*bold* **more** _under_ __score__ ~~gone~~",
    "`code` ```fence```",
    "[text](https://evil.example)",
    "![image](https://evil.example/i.png)",
    "[ref][1] and [1]: https://evil.example",
    "[^1] and [x] done",
    "https://evil.example/page",
    "HTTP://evil.example/page",
    "<https://evil.example>",
    "<script>alert(1)</script> <b>x</b> <!-- c",
    "&lt;b&gt; &#91;x&#93; AT&T",
    "x[#2] and [#99]",
];

/// `text` as a reader should see it: on one line, with straight quotes for
/// backticks.
fn seen(text: &str) -> String {
    let line = text.replace("\\|", "|").replace('`', "'");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    line.trim_end_matches(['\\', ' ']).to_string()
}

/// [`sample`] with `text` in every place that is not code's own.
fn poisoned(text: &str) -> Comparison {
    let mut comparison = sample();
    let evil = |value: &str, url: &str| Evidence {
        // As `Evidence::from_page` has it: cleaned.
        value: codemason_research::recipe::evidence::clean_value(value),
        title: codemason_research::recipe::evidence::clean_value(value),
        quote: value.into(),
        site: value.into(),
        published: Some(value.into()),
        ..ev("", url)
    };
    comparison.topic = text.into();
    comparison.plan.ranked_by = text.into();
    comparison.plan.properties[0].name = text.into();
    for list in [
        &mut comparison.plan.alternatives,
        &mut comparison.plan.also_seen,
        &mut comparison.excluded,
    ] {
        list[0].name = text.into();
        list[0].named_by = vec![text.into()];
    }
    comparison.cells[0][0] = settle(vec![
        evil(text, "https://a.com/1"),
        evil("other", "https://b.com/1"),
    ]);
    comparison.cells[1][0] = settle(vec![evil(text, "https://e.com/1")]);
    comparison.notes = vec![text.into()];
    comparison.verdict = Verdict {
        reasons: vec![reason(0, text)],
        best_for: vec![BestFor {
            need: text.into(),
            alternative: 0,
        }],
        pros_cons: vec![ProsCons {
            pros: vec![text.into()],
            cons: vec![text.into()],
        }],
    };
    comparison
}

#[test]
fn test_pipe_newline_and_markup_stay_in_one_cell() {
    let mut failures = Vec::new();
    for text in HOSTILE {
        let report = render_report(&poisoned(text));
        let tables = tables(section(&report, "Comparison Table"));
        let ok = tables.len() == 1
            && tables[0].0 == ["Property", &seen(text), "Kia Niro"]
            && tables[0].1.len() == 2
            && tables[0].1[0].len() == 3
            && tables[0].1[0][0] == seen(text)
            && tables[0].1[0][1] == format!("{} [#1] (others: other [#2])", seen(text))
            && tables[0].1[1][2] == "Not found";
        if !ok {
            failures.push(format!("{text:?}: {tables:#?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}

#[test]
fn test_untrusted_text_changes_nothing_around_it() {
    // What the report is made of, apart from the words.
    let shape = |report: &str| -> Vec<String> {
        markdown_blocks(report)
            .into_iter()
            .map(|block| match block {
                Block::Heading(level, _) => format!("h{level}"),
                Block::Paragraph(_) => "p".into(),
                Block::ListItem(depth, _) => format!("li{depth}"),
                Block::Code(_) => "code".into(),
                Block::Table(head, rows) => format!("table {}x{}", head.len(), rows.len()),
            })
            .collect()
    };
    let plain = shape(&render_report(&poisoned("plain text")));
    let mut failures = Vec::new();
    for text in HOSTILE {
        let report = render_report(&poisoned(text));
        let html = render_html("t", &report);
        let body = html.split_once("<body>").unwrap().1;
        for tag in [
            "<em>",
            "<strong>",
            "<del>",
            "<img",
            "<script",
            "<b>",
            "evil.example\"",
        ] {
            if body.contains(tag) {
                failures.push(format!("{text:?} gives {tag}"));
            }
        }
        // The span's own code words are the only code.
        if body.matches("<code>").count() != 1 {
            failures.push(format!("{text:?} gives code"));
        }
        // A dropped citation can take a line with it; nothing may be added.
        if !text.contains("[#99]") && shape(&report) != plain {
            failures.push(format!("{text:?} gives {:?}", shape(&report)));
        }
        if main_headings(&report) != SECTIONS {
            failures.push(format!("{text:?} gives {:?}", main_headings(&report)));
        }
        if parse_references(&report).len() != 4 {
            failures.push(format!("{text:?} gives {:?}", parse_references(&report)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_no_bare_address_is_left_for_the_link_maker() {
    // `assemble_document` makes every bare URL of a body a link.
    for text in ["https://evil.example/page", "see HTTP://evil.example now"] {
        let report = render_report(&poisoned(text));
        let lower = report.to_lowercase();
        assert!(!lower.contains("https://evil"), "{report}");
        assert!(!lower.contains("http://evil"), "{report}");
    }
}

#[test]
fn test_sentence_citing_an_unknown_source_is_dropped() {
    let mut comparison = sample();
    let text = "Good value [1]. Won an award [9]. Quiet [0]!";
    comparison.verdict = Verdict {
        // A reason is dropped whole.
        reasons: vec![
            reason(0, "Good value [1]."),
            reason(0, "Large. Won an award [9]."),
            reason(0, "Quiet [0]!"),
        ],
        best_for: vec![
            BestFor {
                need: "an award [9]".into(),
                alternative: 0,
            },
            BestFor {
                need: "space [1]".into(),
                alternative: 0,
            },
        ],
        pros_cons: vec![ProsCons {
            pros: vec![text.into(), "Only an award [9].".into()],
            cons: vec![text.into()],
        }],
    };
    let report = render_report(&comparison);
    assert!(!report.contains("award"), "{report}");
    assert!(!report.contains("Quiet"), "{report}");
    assert!(!report.contains("Large."), "{report}");
    assert_eq!(
        report.matches("- Good value [#1].\n").count(),
        3,
        "{report}"
    );
    assert!(report.contains("space [#1]: Ford Puma"), "{report}");
}

#[test]
fn test_a_citation_cannot_become_a_link() {
    for text in [
        "Buy [1](https://evil.example).",
        "[1]: https://evil.example",
    ] {
        let mut comparison = sample();
        comparison.verdict.reasons = vec![reason(0, text)];
        let html = render_html("t", &render_report(&comparison));
        assert!(!html.contains("href=\"https://evil"), "{html}");
        assert!(html.contains("[#1]"), "{html}");
    }
}

#[test]
fn test_no_eligible_option_says_there_is_no_recommendation() {
    let mut comparison = sample();
    comparison.scores = vec![vec![None, Some(9)], vec![None, None]];
    let report = render_report(&comparison);
    let summary = section(&report, "Executive Summary");
    assert!(
        summary.contains("There is no recommendation, because"),
        "{summary}"
    );
    assert!(!summary.contains("cheaper one"), "{summary}");
    let ranking = section(&report, "Ranking");
    let expected = [
        "| - | Ford Puma | 9.0 | 25%, too little found to recommend |",
        "| - | Kia Niro | - | 0%, too little found to recommend |",
    ];
    assert_eq!(missing(ranking, &expected), Vec::<&str>::new(), "{ranking}");
}

#[test]
fn test_the_summary_starts_with_what_the_ranking_says() {
    let first = "Ford Puma scores highest, with 8.3 out of 10.";
    // (the stored reasons, the summary up to the best-for picks)
    let rows = [
        (
            vec![reason(0, "The cheaper one [1]."), reason(0, "Roomy.")],
            format!("{first}\n\n- The cheaper one [#1].\n- Roomy."),
        ),
        (vec![reason(0, "An award [99].")], first.to_string()),
        (vec![reason(0, " ")], first.to_string()),
        (vec![], first.to_string()),
        // After an edit: not at the top, and not there.
        (
            vec![reason(1, "Cheap."), reason(9, "Cheap.")],
            first.to_string(),
        ),
    ];
    let mut failures = Vec::new();
    for (reasons, expected) in rows {
        let mut comparison = sample();
        comparison.verdict.reasons = reasons;
        let report = render_report(&comparison);
        let summary = section(&report, "Executive Summary").trim();
        if summary.split("\n\nBest if").next() != Some(&expected) {
            failures.push(summary.to_string());
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}

#[test]
fn test_a_higher_score_from_too_little_is_owned_up_to() {
    let mut comparison = sample();
    comparison.scores = vec![vec![Some(8), Some(9)], vec![None, Some(10)]];
    let report = render_report(&comparison);
    let expected =
        "Ford Puma scores highest of the alternatives with enough found, with 8.3 out of 10.\n";
    assert!(
        section(&report, "Executive Summary").contains(expected),
        "{report}"
    );
}

#[test]
fn test_coverage_just_under_half_does_not_read_as_half() {
    let mut comparison = sample();
    comparison.plan.properties = vec![property("Price", 100), property("Boot", 101)];
    comparison.scores = vec![vec![Some(9), None], vec![]];
    let report = render_report(&comparison);
    assert!(report.contains("| 9.0 | 49%, too little"), "{report}");
}

#[test]
fn test_a_tie_at_the_top_is_stated() {
    let mut comparison = sample();
    comparison.scores = vec![vec![Some(8), Some(8)], vec![Some(8), Some(8)]];
    comparison.verdict.reasons = vec![reason(1, "Frugal."), reason(0, "Roomy [1].")];
    let report = render_report(&comparison);
    let summary = section(&report, "Executive Summary");
    let expected = [
        "Ford Puma and Kia Niro are tied at the top, with 8.0 out of 10 each.\n\n\
         - Kia Niro: Frugal.\n- Ford Puma: Roomy [#1].\n",
    ];
    assert_eq!(missing(summary, &expected), Vec::<&str>::new(), "{summary}");
    let ranking = section(&report, "Ranking");
    let expected = ["| 1= | Ford Puma |", "| 1= | Kia Niro |"];
    assert_eq!(missing(ranking, &expected), Vec::<&str>::new(), "{ranking}");
}

#[test]
fn test_a_filled_cell_without_a_score_is_shown() {
    let mut comparison = sample();
    comparison.scores = vec![vec![None, Some(8)], vec![None, Some(8)]];
    let report = render_report(&comparison);
    assert!(report.contains("29,000 GBP (1 source) [#4]"), "{report}");
}

#[test]
fn test_the_index_holds_the_shown_sources_only_and_each_is_cited() {
    let report = render_report(&sample());
    let references = parse_references(&report);
    let got: Vec<(usize, &str, &str)> = references
        .iter()
        .map(|r| (r.number, &*r.kind, &*r.location))
        .collect();
    assert_eq!(
        got,
        [
            (1, "web", "https://a.com/1"),
            (2, "web", "https://c.com/1"),
            (3, "web", "https://b.com/1"),
            (4, "web", "https://e.com/1"),
            (5, "web", "https://d.com/1"),
        ]
    );
    assert_eq!(references[0].title, "About a.com 1");
    assert_eq!(references[0].published.as_deref(), Some("2026-11-02"));
    assert_eq!(cited_source_indices(&report), [1, 2, 3, 4, 5]);
}

/// Addresses with characters that mean something in Markdown.
const ADDRESSES: &[(&str, &str)] = &[
    (
        "https://a.com/x_y_z*w*?q=1&copy;=2#top~~x~~",
        "https://a.com/x_y_z*w*?q=1&copy%3B=2#top~~x~~",
    ),
    ("https://a.com/a|b", "https://a.com/a%7Cb"),
    ("https://a.com/a(b)[c]", "https://a.com/a%28b%29%5Bc%5D"),
    (
        "https://a.com/)](javascript:alert(1)",
        "https://a.com/%29%5D%28javascript:alert%281%29",
    ),
    (
        "https://a.com/a b\n<i>`x`",
        "https://a.com/a%20b%3Ci%3E%60x%60",
    ),
];

#[test]
fn test_addresses_are_links_only_when_http() {
    let mut failures = Vec::new();
    for (url, written) in ADDRESSES {
        let mut comparison = sample();
        comparison.cells = vec![vec![settle(vec![ev("5", url)])]];
        let report = render_report(&comparison);
        let references = parse_references(&report);
        if references.len() != 1 || references[0].location != *written {
            failures.push(format!("{url:?}: {references:?}"));
        }
        let html = render_html("t", &report);
        if html.matches("<a href=\"https://a.com/").count() != 1 {
            failures.push(format!("{url:?} is not one link: {html}"));
        }
    }
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "notes [a](b).md",
        "",
        "ftp://a.com/x",
    ] {
        let mut comparison = sample();
        comparison.cells = vec![vec![settle(vec![ev("5", url)])]];
        let report = render_report(&comparison);
        let references = parse_references(&report);
        if references.len() != 1 || references[0].kind != "other" {
            failures.push(format!("{url:?}: {references:?}"));
        }
        if render_html("t", &report).contains("<a ") {
            failures.push(format!("{url:?} is a link: {report}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}

#[test]
fn test_the_sources_tab_uses_the_reports_numbers() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let name = ResearchName::try_new("suvs").expect("name");
    let sources = dir.path().join("suvs/sources");
    std::fs::create_dir_all(&sources).expect("dirs");
    let mut comparison = sample();
    comparison.plan.alternatives[0].name = "## References Index".into();
    comparison.cells = vec![vec![settle(
        ADDRESSES.iter().map(|(url, _)| ev("5", url)).collect(),
    )]];
    // The files are in the order the pages were read, not that of the table.
    for (place, (url, _)) in ADDRESSES.iter().rev().enumerate() {
        let url = url.replace('\n', "");
        let file = sources.join(format!("web-{:02}.md", place + 11));
        std::fs::write(file, format!("- URL: {url}\n- Title: T\n")).expect("source");
    }
    std::fs::write(
        dir.path().join("suvs/RESEARCH-2026-12-23.md"),
        format!(
            "---\nname: suvs\n---\n# Title: x\n\n{}",
            render_report(&comparison)
        ),
    )
    .expect("report");
    let metas = codemason_research::cluster::load_cited_web_sources(dir.path(), &name).unwrap();
    let files: Vec<(usize, &str)> = metas.iter().map(|m| (m.index, &*m.file)).collect();
    assert_eq!(
        files,
        [
            (1, "web-15.md"),
            (2, "web-14.md"),
            (3, "web-13.md"),
            (4, "web-12.md"),
            (5, "web-11.md")
        ]
    );
}

#[test]
fn test_pages_outside_a_comparisons_index_have_numbers_of_their_own() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let name = ResearchName::try_new("suvs").expect("name");
    let sources = dir.path().join("suvs/sources");
    std::fs::create_dir_all(&sources).expect("dirs");
    // The index has a, c, b, e and d.com, as 1 to 5; x and y are not in it.
    let read = ["x", "e", "a", "y", "d", "b", "c"];
    for (at, site) in read.iter().enumerate() {
        let file = sources.join(format!("web-{:02}.md", at + 1));
        std::fs::write(file, format!("- URL: https://{site}.com/1\n- Title: T\n")).expect("source");
    }
    std::fs::write(
        dir.path().join("suvs/RESEARCH-2026-12-23.md"),
        format!("---\nname: suvs\n---\n\n{}", render_report(&sample())),
    )
    .expect("report");
    let metas = codemason_research::cluster::load_cited_web_sources(dir.path(), &name).unwrap();
    let got: Vec<(usize, &str)> = metas.iter().map(|m| (m.index, &*m.url)).collect();
    assert_eq!(
        got,
        [
            (1, "https://a.com/1"),
            (2, "https://c.com/1"),
            (3, "https://b.com/1"),
            (4, "https://e.com/1"),
            (5, "https://d.com/1"),
            (6, "https://x.com/1"),
            (7, "https://y.com/1"),
        ]
    );
}

type Edit = fn(&mut Comparison);

#[test]
fn test_a_hand_edited_comparison_renders_without_a_panic() {
    let edits: &[(&str, Edit)] = &[
        ("no cells", |c| c.cells.clear()),
        ("no scores", |c| c.scores.clear()),
        ("a row too many", |c| {
            c.cells
                .push(vec![settle(vec![ev("extra", "https://z.com/1")])]);
            c.scores.push(vec![Some(10), Some(10)]);
        }),
        ("cells too many", |c| {
            c.cells[0].push(settle(vec![ev("extra", "https://z.com/1")]));
            c.scores[0].push(Some(10));
        }),
        ("a short row", |c| {
            c.cells[0].truncate(1);
            c.scores[0].clear();
        }),
        ("a choice out of range", |c| c.cells[0][0].chosen = Some(99)),
        ("no choice", |c| c.cells[0][0].chosen = None),
        ("a filled cell without values", |c| {
            c.cells[0][0] = Cell {
                state: CellState::Conflict,
                chosen: Some(0),
                values: Vec::new(),
                together: Vec::new(),
            };
        }),
        ("a weight of 0", |c| {
            for property in &mut c.plan.properties {
                property.weight = 0;
            }
        }),
        ("a score above 10", |c| c.scores[0][0] = Some(255)),
        ("a pick out of range", |c| {
            c.verdict.best_for[0].alternative = 99
        }),
        ("no verdict", |c| c.verdict = Verdict::default()),
        ("no options", |c| c.plan.alternatives.clear()),
        ("no properties", |c| c.plan.properties.clear()),
    ];
    let mut failures = Vec::new();
    for (what, edit) in edits {
        let mut comparison = sample();
        edit(&mut comparison);
        let report = render_report(&comparison);
        if main_headings(&report) != SECTIONS || report.contains("extra") {
            failures.push(format!("{what}: {report}"));
        }
        let cited = cited_source_indices(&report);
        let listed: Vec<usize> = parse_references(&report).iter().map(|r| r.number).collect();
        // The sample's pro cites source 4, which may be gone.
        if cited != listed {
            failures.push(format!("{what}: cited {cited:?}, listed {listed:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}

#[test]
fn test_a_comparison_is_the_same_after_saving() {
    let comparison = sample();
    let saved = serde_json::to_string(&comparison).unwrap();
    assert_eq!(
        serde_json::from_str::<Comparison>(&saved).unwrap(),
        comparison
    );
    // The two later fields may be missing.
    let mut value = serde_json::to_value(&comparison).unwrap();
    let fields = value.as_object_mut().unwrap();
    fields.remove("notes");
    fields.remove("window");
    let loaded: Comparison = serde_json::from_value(value).unwrap();
    assert!(loaded.notes.is_empty() && loaded.window.is_none());
}

/// The viewer shows the reasons that the report prints, and no other.
#[test]
fn test_the_reasons_are_those_of_the_report() {
    let mut comparison = sample();
    comparison.verdict.reasons = vec![
        reason(0, "The cheaper one [1]."),
        reason(1, "The other one [1]."),
        reason(0, "From a page that is not there [99]."),
        reason(0, "  "),
        reason(7, "Of no alternative."),
        reason(0, "The big one."),
    ];
    let reasons = verdict_reasons(&comparison);
    let texts: Vec<&str> = reasons.iter().map(|reason| reason.text.as_str()).collect();
    assert_eq!(texts, ["The cheaper one [1].", "The big one."]);
    let report = render_report(&comparison);
    let summary = section(&report, "Executive Summary");
    assert_eq!(
        missing(summary, &["The cheaper one", "The big one."]),
        [""; 0]
    );
    for text in ["The other one", "not there", "Of no alternative"] {
        assert!(!summary.contains(text), "{summary}");
    }
}

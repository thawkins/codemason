//! What differs between two runs of a comparison.

use codemason_research::ResearchName;
use codemason_research::recipe::compare::{
    CellChange, Comparison, ComparisonChanges, comparison_changes, newest_comparison, settle,
};
use codemason_research::recipe::{Alternative, Better, Evidence, Property, RecipePlan};
use codemason_research::recipe::{RecipeError, ResearchKind};

/// One option: its name, its value for each property, and its scores.
type Row<'a> = (&'a str, &'a [&'a str], &'a [Option<u8>]);

/// A comparison on `properties`. An empty value is a missing cell.
fn comparison(properties: &[&str], rows: &[Row<'_>]) -> Comparison {
    let found = |value: &&str| {
        let page = |value: &&str| Evidence {
            value: (*value).into(),
            quote: format!("It has {value}."),
            url: "https://a.com/1".into(),
            title: "About it".into(),
            site: "a.com".into(),
            published: None,
        };
        settle(
            Some(value)
                .filter(|v| !v.is_empty())
                .map(page)
                .into_iter()
                .collect(),
        )
    };
    Comparison {
        version: 1,
        topic: "small SUVs".into(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: String::new(),
            alternatives: rows
                .iter()
                .map(|(name, _, _)| Alternative {
                    name: (*name).into(),
                    sites: 1,
                    yours: false,
                    named_by: Vec::new(),
                })
                .collect(),
            also_seen: Vec::new(),
            item_kind: "car".into(),
            properties: properties
                .iter()
                .map(|name| Property {
                    name: (*name).into(),
                    look_for: String::new(),
                    better: Better::Higher,
                    weight: 1,
                })
                .collect(),
        },
        cells: rows
            .iter()
            .map(|r| r.1.iter().map(found).collect())
            .collect(),
        scores: rows.iter().map(|r| r.2.to_vec()).collect(),
        verdict: Default::default(),
        excluded: Vec::new(),
        notes: Vec::new(),
        window: None,
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    }
}

const BOTH: [&str; 2] = ["Price", "Boot"];

fn before() -> Comparison {
    comparison(
        &BOTH,
        &[
            ("Ford Puma", &["26,000 GBP", "456 l"], &[Some(8), Some(9)]),
            ("Kia Niro", &["29,000 GBP", ""], &[Some(6), None]),
        ],
    )
}

fn cell(option: &str, property: &str, before: &str, after: &str) -> CellChange {
    let value = |text: &str| Some(text.to_string()).filter(|text| !text.is_empty());
    CellChange {
        option: option.into(),
        property: property.into(),
        before: value(before),
        after: value(after),
    }
}

#[test]
fn test_changed_values_count_also_when_one_appears_or_disappears() {
    let now = comparison(
        &BOTH,
        &[
            ("Ford Puma", &["27,000 GBP", ""], &[Some(8), Some(9)]),
            ("Kia Niro", &["29000 gbp.", "451 l"], &[Some(6), None]),
        ],
    );
    let changes = comparison_changes(Some(&before()), &now);
    let wanted = [
        cell("Ford Puma", "Price", "26,000 GBP", "27,000 GBP"),
        cell("Ford Puma", "Boot", "456 l", ""),
        cell("Kia Niro", "Boot", "", "451 l"),
    ];
    assert_eq!(changes.cells, wanted);
    assert_eq!((changes.count(), &changes.ranking), (3, &None));
    let text = changes.markdown("suvs", false);
    for line in [
        "# Changes in suvs\n",
        "- **Ford Puma**, Price: from 26,000 GBP to 27,000 GBP\n",
        "- **Ford Puma**, Boot: not found this time, was 456 l\n",
        "- **Kia Niro**, Boot: now 451 l, not found before\n",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

#[test]
fn test_a_changed_score_or_plan_order_alone_is_no_change() {
    let now = comparison(
        &["Boot", "price"],
        &[
            ("kia niro", &["", "29,000 GBP"], &[None, Some(7)]),
            ("Ford Puma", &["456 l", "26,000 GBP"], &[Some(9), Some(9)]),
        ],
    );
    let changes = comparison_changes(Some(&before()), &now);
    assert_eq!(changes, ComparisonChanges::default());
    let text = changes.markdown("suvs", false);
    assert!(text.contains("No value, alternative or ranking changed."));
}

#[test]
fn test_added_and_removed_options_count_once_each() {
    let now = comparison(
        &BOTH,
        &[
            ("MG ZS", &["20,000 GBP", "448 l"], &[Some(10), Some(10)]),
            ("Ford Puma", &["26,000 GBP", "456 l"], &[Some(8), Some(9)]),
        ],
    );
    let changes = comparison_changes(Some(&before()), &now);
    assert_eq!(changes.added, ["MG ZS"]);
    assert_eq!(changes.removed, ["Kia Niro"]);
    // The new one leads, but the options in both keep their order.
    assert_eq!((changes.count(), &changes.ranking), (2, &None));
    let text = changes.markdown("suvs", false);
    assert!(text.contains("- **new**: MG ZS\n- **removed**: Kia Niro\n"));
}

#[test]
fn test_a_turned_ranking_counts_once() {
    let scored = |puma: Option<u8>, niro: Option<u8>| {
        comparison(
            &["Price"],
            &[
                ("Ford Puma", &["1"], &[puma]),
                ("Kia Niro", &["2"], &[niro]),
            ],
        )
    };
    let turned = comparison_changes(Some(&scored(Some(8), Some(6))), &scored(Some(6), Some(8)));
    assert_eq!(turned.count(), 1);
    let text = turned.markdown("suvs", false);
    let lines = "## Ranking\n\n- **before**: Ford Puma, Kia Niro\n- **now**: Kia Niro, Ford Puma\n";
    assert!(text.contains(lines), "{text}");

    // Out of a tie the second one leads: the list is in another order.
    let led = comparison_changes(Some(&scored(Some(8), Some(8))), &scored(Some(7), Some(8)));
    assert_eq!(led.count(), 1);
    // Two that share a place, or have none, are in the order of the plan only.
    for score in [Some(8), None] {
        let plan_turned = comparison(
            &["Price"],
            &[
                ("Kia Niro", &["2"], &[score]),
                ("Ford Puma", &["1"], &[score]),
            ],
        );
        let changes = comparison_changes(Some(&scored(score, score)), &plan_turned);
        assert_eq!(changes.count(), 0, "{score:?}");
    }
}

#[test]
fn test_a_first_comparison_has_only_new_options() {
    let changes = comparison_changes(None, &before());
    assert_eq!(changes.added, ["Ford Puma", "Kia Niro"]);
    assert_eq!(changes.count(), 2);
}

#[test]
fn test_a_file_with_missing_parts_can_be_compared() {
    let mut torn = before();
    torn.cells = vec![Vec::new()];
    torn.scores = Vec::new();
    let changes = comparison_changes(Some(&torn), &before());
    assert_eq!(changes.cells.len(), 3);
    let mut blank = before();
    blank.cells[0][0].values[0].value = " ".into();
    assert_eq!(comparison_changes(Some(&blank), &blank).count(), 0);
}

#[test]
fn test_nothing_in_the_changes_is_live() {
    let hostile = "[x](https://evil.example) <b> | ![i](a)";
    let now = comparison(
        &BOTH,
        &[
            ("Ford Puma", &[hostile, "456 l"], &[Some(1), Some(1)]),
            ("Kia Niro", &["29,000 GBP", ""], &[Some(6), None]),
            ("<img src=x>\n# Head", &["", ""], &[None, None]),
        ],
    );
    let changes = comparison_changes(Some(&before()), &now);
    let text = changes.markdown("suvs", false);
    for live in ["[x](", "<b>", "<img", "\n# Head", "![i]"] {
        assert!(
            !text.replace("\\[", "").replace("\\<", "").contains(live),
            "{live}: {text}"
        );
    }
    assert_eq!(text.matches("evil.example").count(), 1, "{text}");
    let html = codemason_research::export::render_html("t", &text);
    assert!(!html.contains("<a ") && !html.contains("<img"), "{html}");
    let cloaked = changes.markdown("suvs", true);
    assert!(!cloaked.contains("https"), "{cloaked}");
}

#[test]
fn test_newest_comparison_is_the_one_of_the_latest_day() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let name = ResearchName::try_new("suvs").unwrap();
    assert_eq!(newest_comparison(dir.path(), &name).unwrap(), None);
    let item = dir.path().join("suvs");
    std::fs::create_dir_all(&item).unwrap();
    let write = |stamp: &str, topic: &str| {
        let mut comparison = before();
        comparison.topic = topic.into();
        let text = serde_json::to_string(&comparison).unwrap();
        std::fs::write(item.join(format!("COMPARISON-{stamp}.json")), text).unwrap();
    };
    for (stamp, topic) in [
        ("2026-12-09", "old"),
        ("2026-12-10", "new"),
        ("zzzz", "a copy"),
    ] {
        write(stamp, topic);
    }
    let newest = newest_comparison(dir.path(), &name).unwrap().unwrap();
    assert_eq!(newest.topic, "new");
    let stamp = codemason_research::recipe::compare::newest_comparison_stamp(dir.path(), &name);
    assert_eq!(stamp.unwrap().as_deref(), Some("2026-12-10"));
    std::fs::write(item.join("COMPARISON-2026-12-11.json"), "{").unwrap();
    let error = newest_comparison(dir.path(), &name).unwrap_err();
    assert!(matches!(error, RecipeError::Comparison { file, .. } if file.contains("12-11")));
}

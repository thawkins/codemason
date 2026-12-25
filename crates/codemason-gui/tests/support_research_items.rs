//! Research items on disk, as the engine writes them, for the tests and the
//! pictures of the viewer. Every name, number and page is made up.

#![allow(dead_code)] // each file that includes this uses a part of it

use std::collections::BTreeMap;
use std::path::Path;

use codemason_app_core::app::research_review_edit::ResearchKind;
use codemason_research::recipe::compare::{
    Cell, CellState, Comparison, Reason, Verdict, render_report,
};
use codemason_research::recipe::track::{
    Change, Changes, DetailChange, Edition, Extras, Newsletter, SNAPSHOT_VERSION, Snapshot,
    TrackItem, render_current, render_update,
};
use codemason_research::recipe::{Alternative, Evidence, Property, RecipePlan};
use codemason_research::support::SiteType;

/// What the page `site`/`page` says.
pub fn said(value: &str, quote: &str, site: &str, page: &str) -> Evidence {
    Evidence {
        value: value.to_string(),
        quote: quote.to_string(),
        url: format!("https://{site}/{page}"),
        title: format!("Page {page}"),
        site: site.to_string(),
        published: Some("2026-12-02".to_string()),
    }
}

/// A cell in `state` with `values`.
pub fn cell(state: CellState, values: Vec<Evidence>) -> Cell {
    Cell {
        state,
        chosen: (!values.is_empty()).then_some(0),
        values,
        together: Vec::new(),
    }
}

/// A comparison of `names` by `properties` (a name and its importance), without any
/// cell yet.
pub fn comparison_of(names: &[&str], properties: &[(&str, u8)]) -> Comparison {
    let option = |name: &&str| Alternative {
        name: (*name).to_string(),
        sites: 1,
        yours: false,
        named_by: Vec::new(),
    };
    let property = |(name, weight): &(&str, u8)| Property {
        weight: *weight,
        ..Property::named(name)
    };
    let types = [
        ("maker.example", SiteType::Company),
        ("magazine.example", SiteType::Specialist),
        ("news.example", SiteType::News),
    ];
    Comparison {
        version: 1,
        topic: "small SUVs".to_string(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: "overall".to_string(),
            alternatives: names.iter().map(option).collect(),
            also_seen: Vec::new(),
            item_kind: "small SUV".to_string(),
            properties: properties.iter().map(property).collect(),
        },
        cells: Vec::new(),
        scores: Vec::new(),
        verdict: Verdict::default(),
        excluded: Vec::new(),
        notes: Vec::new(),
        window: None,
        site_types: types.map(|(site, kind)| (site.to_string(), kind)).into(),
        copies: codemason_research::Copies::default(),
    }
}

/// Three cars: the pages disagree on the price of the first one, and nothing was
/// found on its range.
pub fn small_suvs() -> Comparison {
    use CellState::{Agreed, Conflict, Missing, Single};
    let names = ["Ford Puma", "Kia Niro", "Nissan Juke"];
    let mut comparison = comparison_of(&names, &[("Price", 5), ("Boot space", 3), ("Range", 1)]);
    let one = |value: &str, quote: &str, site: &str, page: &str| {
        cell(Single, vec![said(value, quote, site, page)])
    };
    let price = vec![
        said(
            "26,000 pounds",
            "from 26,000 pounds",
            "maker.example",
            "puma",
        ),
        said(
            "24,500 pounds",
            "starts at 24,500 pounds",
            "news.example",
            "prices",
        ),
    ];
    let boot = vec![
        said(
            "456 litres",
            "a boot of 456 litres",
            "maker.example",
            "puma",
        ),
        said(
            "456 litres",
            "456 litres with the seats up",
            "magazine.example",
            "boots",
        ),
    ];
    comparison.cells = vec![
        vec![
            cell(Conflict, price),
            cell(Agreed, boot),
            cell(Missing, Vec::new()),
        ],
        vec![
            one(
                "31,000 pounds",
                "yours for 31,000 pounds",
                "news.example",
                "niro",
            ),
            one(
                "475 litres",
                "475 litres of room",
                "magazine.example",
                "boots",
            ),
            one(
                "285 miles",
                "285 miles on a charge",
                "magazine.example",
                "range",
            ),
        ],
        vec![
            one("27,500 pounds", "now 27,500 pounds", "news.example", "juke"),
            one(
                "422 litres",
                "holds 422 litres",
                "magazine.example",
                "boots",
            ),
            one(
                "150 miles",
                "150 miles in the cold",
                "news.example",
                "winter",
            ),
        ],
    ];
    comparison.scores = vec![
        vec![Some(8), Some(8), None],
        vec![Some(5), Some(9), Some(10)],
        vec![Some(7), Some(6), Some(5)],
    ];
    comparison.verdict.reasons = vec![Reason {
        alternative: 0,
        text: "It costs the least of the three [1].".to_string(),
    }];
    comparison
}

/// Twelve alternatives by twelve properties, the most that a comparison can have.
pub fn twelve_by_twelve() -> Comparison {
    let names: Vec<String> = (1..=12)
        .map(|n| format!("Example Motors Family Estate {n} Hybrid Touring"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let properties = [
        ("Price", 5),
        ("Boot space", 4),
        ("Fuel use in town and on the motorway", 4),
        ("Safety rating", 5),
        ("Warranty", 3),
        ("Towing weight", 1),
        ("Insurance group", 3),
        ("Length", 2),
        ("Rear legroom", 3),
        ("Road tax", 2),
        ("Noise at 70 mph", 2),
        ("Service interval", 1),
    ];
    let mut comparison = comparison_of(&names, &properties);
    for option in 0..12 {
        let mut cells = Vec::new();
        let mut scores = Vec::new();
        for property in 0..12 {
            let n = option * 5 + property * 3;
            if n % 7 == 6 {
                cells.push(cell(CellState::Missing, Vec::new()));
                scores.push(None);
                continue;
            }
            let value = format!("{} units", 120 + n);
            let quote = format!("the test measured {value}");
            let found = said(
                &value,
                &quote,
                "magazine.example",
                &format!("test-{option}"),
            );
            cells.push(cell(CellState::Single, vec![found]));
            scores.push(u8::try_from(4 + n % 6).ok());
        }
        comparison.cells.push(cells);
        comparison.scores.push(scores);
    }
    comparison
}

/// `text` with the frontmatter of an item of type `kind`.
fn with_frontmatter(name: &str, kind: &str, day: &str, text: &str) -> String {
    format!(
        "---\nname: {name}\ntitle: {name}\ntopic: small SUVs\nstatus: complete\ntype: {kind}\n\
         created: {day}T09:00:00Z\nmodified: {day}T09:00:00Z\n---\n\n{text}\n"
    )
}

/// Write the report and the comparison of `day` into the item's `folder`.
pub fn write_comparison(folder: &Path, day: &str, comparison: &Comparison) {
    std::fs::create_dir_all(folder).expect("item folder");
    let json = serde_json::to_string(comparison).expect("a comparison");
    std::fs::write(folder.join(format!("COMPARISON-{day}.json")), json).expect("comparison");
    let report = with_frontmatter("small-suvs", "compare", day, &render_report(comparison));
    std::fs::write(folder.join(format!("RESEARCH-{day}.md")), report).expect("report");
}

pub fn edition(text: &str) -> Edition {
    text.parse().expect("an edition")
}

fn item(title: &str, price: &str) -> TrackItem {
    let found = said(title, &format!("{title} is out"), "news.example", "models");
    let paid = said(price, &format!("costs {price}"), "maker.example", "prices");
    TrackItem {
        id: title.to_lowercase(),
        title: title.to_string(),
        details: [("price".to_string(), paid)].into(),
        detail_dates: BTreeMap::new(),
        detail_floors: BTreeMap::new(),
        replaced_values: BTreeMap::new(),
        ended: false,
        ending: None,
        overruled_endings: Vec::new(),
        evidence: vec![found],
        first_seen: edition("2026-12-01"),
        last_confirmed: edition("2026-12-22"),
        last_checked: Some(edition("2026-12-22")),
        misses: 0,
    }
}

/// Write a tracker that ran first on `2026-12-01`, and then for each of `editions`,
/// oldest first. Its report is of the last run.
pub fn write_tracker(folder: &Path, editions: &[&str]) {
    std::fs::create_dir_all(folder).expect("item folder");
    let mut before = edition("2026-12-01");
    let snapshot = |edition: &Edition| Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition.clone(),
        topic: "AI models".to_string(),
        started_from: None,
        items: vec![item("Lyra 2", "3 dollars"), item("Corvus Mini", "1 dollar")],
        site_types: [
            ("news.example".to_string(), SiteType::News),
            ("maker.example".to_string(), SiteType::Company),
        ]
        .into(),
        copies: codemason_research::Copies::default(),
    };
    let save = |edition: &Edition| {
        let json = serde_json::to_string(&snapshot(edition)).expect("a snapshot");
        std::fs::write(folder.join(format!("SNAPSHOT-{edition}.json")), json).expect("snapshot");
    };
    save(&before);
    for (at, text) in editions.iter().enumerate() {
        let now = edition(text);
        let changes = Changes {
            added: vec![item(&format!("Model {}", at + 1), "2 dollars")],
            changed: vec![Change {
                item: item("Lyra 2", "3 dollars"),
                details: vec![DetailChange {
                    name: "price".to_string(),
                    before: said("4 dollars", "costs 4 dollars", "maker.example", "old"),
                    after: said("3 dollars", "costs 3 dollars", "maker.example", "prices"),
                }],
                back: false,
            }],
            unchanged: 24,
            ..Changes::default()
        };
        let words = Newsletter {
            opening: format!("This is the news of {text}."),
            ..Newsletter::plain("AI models")
        };
        let types = snapshot(&now).site_types;
        let extras = Extras {
            site_types: Some(&types),
            ..Extras::default()
        };
        let news = render_update("AI models", &before, &now, &words, &changes, None, &extras);
        std::fs::write(folder.join(format!("UPDATE-{now}.md")), news).expect("newsletter");
        save(&now);
        before = now;
    }
    let current = render_current(&snapshot(&before), None, &Extras::default());
    let day = &before.date;
    let report = with_frontmatter("ai-models", "track", day, &current);
    std::fs::write(folder.join(format!("RESEARCH-{day}.md")), report).expect("report");
}

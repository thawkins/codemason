//! The cells of a comparison: reading an option's values from a page and
//! settling the values of several pages.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::recipe::compare::{
    Cell, CellState, choose, empty_properties, extract_page, resolve_conflicts, settle,
};
use codemason_research::recipe::{Better, Evidence, Property};
use codemason_research::{AskModel, NoopObserver, RecipeError, RecipeModel, RunCancel, Source};
use serde_json::{Value, json};

/// Gives the same reply to every ask and records the prompts.
struct Scripted {
    reply: Result<String, &'static str>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl AskModel for Scripted {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        self.asked.lock().unwrap().push(prompt.to_string());
        self.reply.clone().map_err(|e| anyhow::anyhow!(e))
    }
}

impl Scripted {
    fn replying(reply: Value) -> Arc<Self> {
        Arc::new(Self {
            reply: Ok(reply.to_string()),
            asked: Mutex::default(),
        })
    }

    fn failing() -> Arc<Self> {
        Arc::new(Self {
            reply: Err("the provider is down"),
            asked: Mutex::default(),
        })
    }

    fn recipe(self: &Arc<Self>) -> RecipeModel {
        RecipeModel::new(self.clone(), Arc::new(NoopObserver), RunCancel::new())
    }

    fn asks(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn page_at(url: &str, title: &str, body: &str) -> Source {
    serde_json::from_value(json!({
        "source_type": "web",
        "url": url,
        "title": title,
        "captured_at": "2026-12-01T00:00:00Z",
        "body_path": "",
        "body": body,
    }))
    .expect("a web source")
}

fn page(body: &str) -> Source {
    page_at("https://a.com/puma", "Review", body)
}

/// The evidence a page at `url` gives for `value`.
fn ev(value: &str, url: &str) -> Evidence {
    let source = page_at(url, "Review", &format!("It says {value} here."));
    Evidence::from_page(&source, value, &format!("It says {value} here.")).expect("evidence")
}

fn property(name: &str) -> Property {
    Property {
        name: name.into(),
        look_for: format!("the {name}"),
        better: Better::Higher,
        weight: 3,
    }
}

// --- settle ----------------------------------------------------------------

#[test]
fn test_two_sites_same_value_agree() {
    let values = vec![
        ev("456 L", "https://a.com/1"),
        ev("456 L", "https://b.com/1"),
    ];
    let cell = settle(values.clone());
    assert_eq!(cell.state, CellState::Agreed);
    assert_eq!(cell.chosen, Some(0));
    assert_eq!(cell.values, values);
}

#[test]
fn test_two_pages_one_site_is_single() {
    let cell = settle(vec![
        ev("456 L", "https://a.com/1"),
        ev("456 L", "https://www.a.com/2"),
    ]);
    assert_eq!(cell.state, CellState::Single);
    assert_eq!(cell.chosen, Some(0));
    assert_eq!(cell.values.len(), 2);
}

#[test]
fn test_a_page_without_a_site_never_counts_towards_agreement() {
    let mut local = ev("456 L", "https://b.com/1");
    local.site = String::new();
    let cell = settle(vec![ev("456 L", "https://a.com/1"), local.clone()]);
    assert_eq!(cell.state, CellState::Single);
    let cell = settle(vec![local]);
    assert_eq!(cell.state, CellState::Single);
}

#[test]
fn test_different_values_conflict_and_all_stay() {
    let values = vec![
        ev("456 L", "https://a.com/1"),
        ev("410 L", "https://b.com/1"),
        ev("410 l", "https://c.com/1"),
    ];
    let cell = settle(values.clone());
    assert_eq!(cell.state, CellState::Conflict);
    // The value backed by the most sites, as its first piece of evidence has it.
    assert_eq!(cell.chosen, Some(1));
    assert_eq!(cell.values, values);
}

#[test]
fn test_a_tie_between_values_takes_the_first() {
    // Also two values from one site are a conflict.
    let cell = settle(vec![
        ev("456 L", "https://a.com/1"),
        ev("410 L", "https://a.com/2"),
    ]);
    assert_eq!(cell.state, CellState::Conflict);
    assert_eq!(cell.chosen, Some(0));
}

#[test]
fn test_exact_repeats_are_dropped() {
    let cell = settle(vec![
        ev("456 L", "https://a.com/1"),
        ev("456 L", "https://a.com/1"),
        ev("456 l", "https://a.com/1"),
    ]);
    let values: Vec<&str> = cell.values.iter().map(|v| v.value.as_str()).collect();
    assert_eq!(values, ["456 L", "456 l"]);
}

#[test]
fn test_no_values_is_missing() {
    let cell = settle(Vec::new());
    assert_eq!(cell.state, CellState::Missing);
    assert_eq!(cell.chosen, None);
    assert_eq!(cell.values, []);
}

#[test]
fn test_values_differing_only_in_spacing_and_case_agree() {
    let cell = settle(vec![
        ev("456 L", "https://a.com"),
        ev("456 l.", "https://b.com"),
    ]);
    assert_eq!(cell.state, CellState::Agreed);
    for (a, b) in [
        ("456L", "456  l"),
        ("Yes!", "yes"),
        ("5 1/2 in", "5 1/2in."),
    ] {
        let cell = settle(vec![ev(a, "https://a.com"), ev(b, "https://b.com")]);
        assert_eq!(cell.state, CellState::Agreed, "{a} / {b}");
    }
}

#[test]
fn test_values_that_differ_in_more_stay_apart() {
    for (a, b) in [
        ("456 L", "4.56 L"),
        ("-5", "5"),
        ("10%", "10"),
        ("5 1/2", "51/2"),
        ("C+", "C"),
    ] {
        let cell = settle(vec![ev(a, "https://a.com"), ev(b, "https://b.com")]);
        assert_eq!(cell.state, CellState::Conflict, "{a} / {b}");
    }
}

#[test]
fn test_a_cell_is_saved_with_a_snake_case_state() {
    let cell = settle(vec![ev("456 L", "https://a.com")]);
    let saved = serde_json::to_value(&cell).unwrap();
    assert_eq!(saved["state"], "single");
    assert_eq!(serde_json::from_value::<Cell>(saved).unwrap(), cell);
}

// --- choose and empty_properties -------------------------------------------

#[test]
fn test_choose_changes_only_the_chosen_value() {
    let mut cell = settle(vec![
        ev("456 L", "https://a.com"),
        ev("410 L", "https://b.com"),
    ]);
    let before = cell.clone();
    assert!(choose(&mut cell, 1));
    assert_eq!(cell.chosen, Some(1));
    assert_eq!(cell.state, CellState::Conflict);
    assert_eq!(cell.values, before.values);
}

#[test]
fn test_choose_rejects_an_index_out_of_range() {
    let mut cell = settle(vec![
        ev("456 L", "https://a.com"),
        ev("410 L", "https://b.com"),
    ]);
    let before = cell.clone();
    assert!(!choose(&mut cell, 2));
    assert_eq!(cell, before);
    let mut missing = settle(Vec::new());
    assert!(!choose(&mut missing, 0));
    assert_eq!(missing.chosen, None);
}

#[test]
fn test_empty_properties_are_the_missing_and_the_unfilled() {
    let properties = [property("Boot"), property("Price"), property("Range")];
    let cells = [
        settle(vec![ev("456 L", "https://a.com")]),
        settle(Vec::new()),
    ];
    let names: Vec<&str> = empty_properties(&cells, &properties)
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["Price", "Range"]);
}

// --- extract_page ----------------------------------------------------------

const BODY: &str = "The Ford Puma boot holds 456 litres. It costs from 26,000 pounds. \
The Ford Puma has a manual gearbox. The warranty is three years.";

fn answer(property: usize, value: &str, quote: &str) -> Value {
    json!({"property": property, "value": value, "quote": quote})
}

async fn extract(reply: Value, properties: &[&str]) -> Vec<Option<String>> {
    let model = Scripted::replying(reply);
    let properties: Vec<Property> = properties.iter().map(|name| property(name)).collect();
    extract_page(&model.recipe(), "Ford Puma", &[], &properties, &page(BODY))
        .await
        .unwrap()
        .into_iter()
        .map(|found| found.map(|evidence| evidence.value))
        .collect()
}

fn some(value: &str) -> Option<String> {
    Some(value.to_string())
}

#[tokio::test]
async fn test_each_value_goes_to_its_own_property() {
    let got = extract(
        json!([
            answer(2, "Manual", "has a manual gearbox"),
            answer(7, "three years", "The warranty is three years"),
            answer(0, "456 litres", "boot holds 456 litres"),
            answer(0, "26,000 pounds", "costs from 26,000 pounds"),
        ]),
        &["Boot", "Price", "Gearbox"],
    )
    .await;
    assert_eq!(got, [some("456 litres"), None, some("Manual")]);
}

#[tokio::test]
async fn test_quote_not_in_page_is_dropped() {
    let got = extract(
        json!([
            answer(0, "456 litres", "the boot swallows 456 litres"),
            // A later entry that holds up is used.
            answer(1, "26,000 pounds", "the price is 26,000 pounds"),
            answer(1, "26,000 pounds", "costs from 26,000 pounds"),
        ]),
        &["Boot", "Price"],
    )
    .await;
    assert_eq!(got, [None, some("26,000 pounds")]);
}

#[tokio::test]
async fn test_a_value_that_says_nothing_was_found_is_dropped() {
    let nothing = [
        "",
        " ",
        "-",
        "--",
        "?",
        "n/a",
        "N/A.",
        "Unknown",
        "Not stated",
        "not specified",
        "Not mentioned.",
        "not found",
        "not given",
        "not provided",
        "not listed",
        "none stated",
    ];
    for value in nothing {
        let got = extract(
            json!([answer(0, value, "The warranty is three years")]),
            &["Boot"],
        )
        .await;
        assert_eq!(got, [None], "{value:?}");
    }
    // "none" and "not available" are facts about an option.
    for value in ["None", "Not available"] {
        let got = extract(json!([answer(0, value, "has a manual gearbox")]), &["Boot"]).await;
        assert_eq!(got, [some(value)]);
    }
}

#[tokio::test]
async fn test_the_digits_of_a_value_must_be_in_its_quote() {
    let rows = [
        ("456 litres", "boot holds 456 litres", true),
        ("456L", "boot holds 456 litres", true),
        ("26000 pounds", "costs from 26,000 pounds", true),
        ("26,000", "costs from 26,000 pounds", true),
        ("45 litres", "boot holds 456 litres", false),
        ("4.56 litres", "boot holds 456 litres", false),
        ("465 litres", "boot holds 456 litres", false),
        ("3 years", "The warranty is three years", false),
        ("456 to 1216 litres", "boot holds 456 litres", false),
    ];
    for (value, quote, kept) in rows {
        let got = extract(json!([answer(0, value, quote)]), &["Boot"]).await;
        assert_eq!(got[0].is_some(), kept, "{value} from {quote}");
    }
}

#[tokio::test]
async fn test_a_number_or_null_value_does_not_spoil_the_reply() {
    let got = extract(
        json!([
            {"property": 0, "value": 456, "quote": "boot holds 456 litres"},
            {"property": 1, "value": null, "quote": null},
            {"property": 2},
        ]),
        &["Boot", "Price", "Gearbox"],
    )
    .await;
    assert_eq!(got, [some("456"), None, None]);
}

#[tokio::test]
async fn test_the_prompt_asks_for_this_option_only() {
    let model = Scripted::replying(json!([]));
    let found = extract_page(
        &model.recipe(),
        "Ford Puma",
        &[],
        &[property("Boot"), property("Price")],
        &page(BODY),
    )
    .await
    .unwrap();
    assert_eq!(found, [None, None]);
    let prompt = model.asked.lock().unwrap().join("");
    for part in [
        "several products",
        "only values that the page states for this option",
        "words that state the value",
        "0: Boot - the Boot",
        "1: Price - the Price",
        "Ford Puma",
    ] {
        assert!(prompt.contains(part), "{part} is missing: {prompt}");
    }
}

#[tokio::test]
async fn test_a_page_that_names_the_option_only_in_its_title_is_read() {
    let model = Scripted::replying(json!([answer(0, "456 litres", "boot holds 456 litres")]));
    let source = page_at(
        "https://a.com/1",
        "Ford Puma review",
        "Its boot holds 456 litres.",
    );
    let found = extract_page(
        &model.recipe(),
        "Ford Puma",
        &[],
        &[property("Boot")],
        &source,
    )
    .await
    .unwrap();
    assert!(found[0].is_some());
}

#[tokio::test]
async fn test_no_ask_when_there_is_nothing_to_read() {
    let model = Scripted::failing();
    let recipe = model.recipe();
    let properties = [property("Boot"), property("Price")];
    for body in ["The Nissan Juke boot holds 422 litres.", "  "] {
        let found = extract_page(&recipe, "Ford Puma", &[], &properties, &page(body))
            .await
            .unwrap();
        assert_eq!(found, [None, None], "{body:?}");
    }
    let found = extract_page(&recipe, "Ford Puma", &[], &[], &page(BODY))
        .await
        .unwrap();
    assert_eq!(found, []);
    assert_eq!(model.asks(), 0);
}

#[tokio::test]
async fn test_a_model_error_from_a_page_is_returned() {
    let model = Scripted::failing();
    let result = extract_page(
        &model.recipe(),
        "Ford Puma",
        &[],
        &[property("Boot")],
        &page(BODY),
    )
    .await;
    assert!(
        matches!(result, Err(RecipeError::Model { .. })),
        "{result:?}"
    );
}

// --- resolve_conflicts -----------------------------------------------------

/// Boot: a conflict. Price: agreed. Range: a conflict.
fn mixed_cells() -> ([Property; 3], [Cell; 3]) {
    let cells = [
        settle(vec![
            ev("456 L", "https://a.com"),
            ev("410 L", "https://b.com"),
        ]),
        settle(vec![ev("9", "https://a.com"), ev("9", "https://b.com")]),
        settle(vec![
            ev("300 km", "https://a.com"),
            ev("350 km", "https://b.com"),
        ]),
    ];
    (
        [property("Boot"), property("Price"), property("Range")],
        cells,
    )
}

#[tokio::test]
async fn test_one_ask_chooses_among_the_values_of_every_conflict() {
    let model = Scripted::replying(json!([
        {"property": 2, "choice": 1},
        {"property": 0, "choice": 1},
        {"property": 0, "choice": 0},
        {"property": 1, "choice": 1},
        {"property": 9, "choice": 1},
    ]));
    let (properties, mut cells) = mixed_cells();
    let before = cells.clone();
    resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells)
        .await
        .unwrap();
    assert_eq!(
        cells.each_ref().map(|c| c.chosen),
        [Some(1), Some(0), Some(1)]
    );
    assert_eq!(
        cells.each_ref().map(|c| c.state),
        before.each_ref().map(|c| c.state)
    );
    assert_eq!(model.asks(), 1);
    let prompt = model.asked.lock().unwrap().join("");
    for part in ["456 L", "410 L", "300 km", "350 km", "a.com", "Ford Puma"] {
        assert!(prompt.contains(part), "{part} is missing: {prompt}");
    }
    assert!(!prompt.contains("Price"), "{prompt}");
}

#[tokio::test]
async fn test_a_bad_choice_leaves_the_default() {
    let model = Scripted::replying(json!([{"property": 0, "choice": 5}]));
    let (properties, mut cells) = mixed_cells();
    let before = cells.clone();
    resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells)
        .await
        .unwrap();
    assert_eq!(cells, before);
}

#[tokio::test]
async fn test_no_conflicts_means_no_ask() {
    let model = Scripted::failing();
    let mut cells = [settle(Vec::new()), settle(vec![ev("9", "https://a.com")])];
    let properties = [property("Boot"), property("Price")];
    resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells)
        .await
        .unwrap();
    assert_eq!(model.asks(), 0);
}

#[tokio::test]
async fn test_a_model_error_on_conflicts_leaves_the_cells() {
    let model = Scripted::failing();
    let (properties, mut cells) = mixed_cells();
    let before = cells.clone();
    let result = resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells).await;
    assert!(
        matches!(result, Err(RecipeError::Model { .. })),
        "{result:?}"
    );
    assert_eq!(cells, before);
}

// --- thousands -------------------------------------------------------------

#[test]
fn test_grouped_thousands_are_the_same_value() {
    let rows = [
        ("1,200", "1200", CellState::Agreed),
        ("1 200", "1,200", CellState::Agreed),
        ("1\u{a0}200", "1200", CellState::Agreed),
        ("1\u{202f}200", "1200", CellState::Agreed),
        ("1,216.5 kg", "1216.5 kg", CellState::Agreed),
        ("\u{a3}26,995", "\u{a3}26995", CellState::Agreed),
        ("\u{a3}26 995", "\u{a3}26,995", CellState::Agreed),
        ("1,234,567", "1234567", CellState::Agreed),
        ("1 234 567", "1,234,567", CellState::Agreed),
        ("5 1/2", "51/2", CellState::Conflict),
        ("4,56", "456", CellState::Conflict),
        ("1,2", "12", CellState::Conflict),
        ("4.560", "4560", CellState::Conflict),
        ("12 345 67", "1234567", CellState::Conflict),
        ("10%", "10", CellState::Conflict),
        ("2024 205 hp", "2024205 hp", CellState::Conflict),
        ("1 2000", "12000", CellState::Conflict),
        ("1, 200", "1200", CellState::Conflict),
        ("1,234 567", "1234567", CellState::Conflict),
        ("1.5 200", "1.5200", CellState::Conflict),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(a, b, state)| {
            let cell = settle(vec![ev(a, "https://a.com"), ev(b, "https://b.com")]);
            (cell.state != *state).then(|| format!("{a:?} / {b:?}: {:?}", cell.state))
        })
        .collect();
    assert_eq!(wrong, Vec::<String>::new());
}

#[tokio::test]
async fn test_a_grouped_number_in_the_quote_supports_the_value() {
    let rows = [
        ("26,995", "It costs \u{a3}26 995 new", true),
        ("\u{a3}26995", "It costs \u{a3}26\u{a0}995 new", true),
        ("26 995", "It costs \u{a3}26\u{202f}995 new", true),
        ("26995", "It costs \u{a3}26,995 new", true),
        ("1,216.5 kg", "It weighs 1216.5 kg", true),
        ("1234567", "Sales reached 1 234 567", true),
        ("205 hp", "The 2024 205 hp model", true),
        // A part of a grouped number is not that number.
        ("995", "It costs \u{a3}26 995 new", false),
    ];
    let mut wrong = Vec::new();
    for (value, quote, kept) in rows {
        let model = Scripted::replying(json!([answer(0, value, quote)]));
        let source = page(&format!("Ford Puma. {quote}."));
        let found = extract_page(
            &model.recipe(),
            "Ford Puma",
            &[],
            &[property("Price")],
            &source,
        )
        .await
        .unwrap();
        if found[0].is_some() != kept {
            wrong.push(format!("{value:?} from {quote:?}"));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

// --- what a quote supports -------------------------------------------------

/// The rows whose value is kept or dropped against expectation. Each row is
/// the page's text, the value, the quote and whether the value is kept.
async fn wrongly_read(
    alternative: &str,
    others: &[&str],
    rows: &[(&str, &str, &str, bool)],
) -> Vec<String> {
    let others: Vec<String> = others.iter().map(|name| name.to_string()).collect();
    let mut wrong = Vec::new();
    for &(text, value, quote, kept) in rows {
        let model = Scripted::replying(json!([answer(0, value, quote)]));
        let source = page_at("https://a.com/1", alternative, text);
        let found = extract_page(
            &model.recipe(),
            alternative,
            &others,
            &[property("Boot")],
            &source,
        )
        .await
        .unwrap();
        if found[0].is_some() != kept {
            wrong.push(format!(
                "{value:?} quoted {quote:?} on {text:?}: kept is {}",
                !kept
            ));
        }
    }
    wrong
}

#[tokio::test]
async fn test_a_quote_does_not_cut_a_number_of_the_page() {
    const PAGE: &str = "The boot holds 456 litres. It costs from 26,995 pounds. \
        A 1.25 litre engine. It weighs 1 216 kg. It works at -20 C. A .5 mm gap.";
    let rows = [
        (PAGE, "6 litres", "6 litres", false),
        (PAGE, "45", "boot holds 45", false),
        (PAGE, "26", "costs from 26", false),
        (PAGE, "995", "995 pounds", false),
        (PAGE, "25 litre", "25 litre engine", false),
        (PAGE, "1", "It weighs 1", false),
        (PAGE, "216 kg", "216 kg", false),
        (PAGE, "20 C", "20 C", false),
        (PAGE, "5 mm", "5 mm gap", false),
        (
            "The boot holds 456. It is big.",
            "456",
            "boot holds 456.",
            true,
        ),
        (PAGE, "456 litres", "boot holds 456 litres", true),
        (PAGE, "-20 C", "-20 C", true),
        // Cut in one place and whole in another.
        ("Range 1456 km. Range 456 km.", "456 km", "456 km", true),
    ];
    assert_eq!(
        wrongly_read("Ford Puma", &[], &rows).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn test_sign_currency_point_and_scale_must_match() {
    let rows = [
        ("-20 C", "20 C", false),
        ("20 C", "-20 C", false),
        ("\u{2212}20 C", "20 C", false),
        ("\u{2212}20 C", "-20 C", true),
        ("(-20 C)", "-20", true),
        ("from 20-30 mm", "20", true),
        ("from 20-30 mm", "30", true),
        ("from 20-30 mm", "-30", false),
        ("\u{a3}26,995", "$26,995", false),
        ("\u{a3}26,995", "\u{a3}26,995", true),
        ("\u{a3}26,995", "26,995", true),
        ("26 euros", "\u{20ac}26", false),
        (".5 mm", "5 mm", false),
        (".5 mm", "0.5 mm", true),
        ("0.5 mm", ".5 mm", true),
        ("costs 26k", "26", false),
        ("costs 26 thousand", "26", false),
        ("costs 26 million", "26", false),
        ("costs 26bn", "26", false),
        ("costs 26 billion", "26", false),
        ("costs 26k", "26 million", false),
        ("costs 26k", "26k", true),
        ("costs 26k", "26 thousand", true),
        ("costs 26 million", "26m", true),
        ("costs 26bn", "26 billion", true),
        ("5 m long", "5", true),
        ("26 km away", "26", true),
    ];
    // The page is the quote, with the option in its title.
    let rows = rows.map(|(quote, value, kept)| (quote, value, quote, kept));
    assert_eq!(
        wrongly_read("Ford Puma", &[], &rows).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn test_a_quote_that_names_another_option_is_dropped() {
    let row = |quote: &'static str, value: &'static str, kept| (quote, value, quote, kept);
    let mut wrong = wrongly_read(
        "Ford Puma",
        &["Nissan Juke", "Ford Puma"],
        &[
            row("The Nissan Juke boot holds 422 litres", "422 litres", false),
            row("The boot holds 456 litres", "456 litres", true),
            row(
                "The Ford Puma beats the Nissan Juke: 456 litres",
                "456",
                true,
            ),
        ],
    )
    .await;
    let pro = row("The iPhone 15 Pro weighs 187 g", "187 g", false);
    let plain = row("The iPhone 15 weighs 171 g", "171 g", true);
    wrong.extend(wrongly_read("iPhone 15", &["iPhone 15 Pro"], &[pro, plain]).await);
    let pro = (pro.0, pro.1, pro.2, true);
    let plain = (plain.0, plain.1, plain.2, false);
    wrong.extend(wrongly_read("iPhone 15 Pro", &["iPhone 15"], &[pro, plain]).await);
    assert_eq!(wrong, Vec::<String>::new());
}

#[tokio::test]
async fn test_a_listed_name_does_not_join_the_number_after_it() {
    let page = "The iPhone 15 256 GB costs more.";
    let rows = [
        (page, "256 GB", "iPhone 15 256 GB", true),
        (page, "256 GB", "256 GB", true),
    ];
    assert_eq!(
        wrongly_read("iPhone 15", &[], &rows).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn test_an_option_named_only_past_what_the_model_sees_is_not_asked_about() {
    let model = Scripted::failing();
    let body = format!("{} The Ford Puma.", "More about cars. ".repeat(2_000));
    let found = extract_page(
        &model.recipe(),
        "Ford Puma",
        &[],
        &[property("Boot")],
        &page(&body),
    )
    .await;
    assert_eq!(found.ok(), Some(vec![None]));
    assert_eq!(model.asks(), 0);
}

#[tokio::test]
async fn test_an_unusable_property_number_costs_only_its_entry() {
    let got = extract(
        json!([
            {"property": -1, "value": "456 litres", "quote": "boot holds 456 litres"},
            {"property": "x", "value": "456 litres", "quote": "boot holds 456 litres"},
            {"value": "456 litres", "quote": "boot holds 456 litres"},
            {"property": "1", "value": "Manual", "quote": "a manual gearbox"},
        ]),
        &["Boot", "Gearbox"],
    )
    .await;
    assert_eq!(got, [None, some("Manual")]);
}

#[tokio::test]
async fn test_an_unusable_choice_costs_only_its_entry() {
    let model = Scripted::replying(json!([
        {"property": -1, "choice": 1},
        {"property": 0, "choice": -1},
        {"property": 0, "choice": null},
        {"property": "2", "choice": "1"},
    ]));
    let (properties, mut cells) = mixed_cells();
    let result = resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        cells.each_ref().map(|c| c.chosen),
        [Some(0), Some(0), Some(1)]
    );
}

#[tokio::test]
async fn test_a_scale_word_after_the_quote_is_not_cut_off() {
    let rows = [
        ("It costs 26k new", "26", "costs 26", false),
        ("It costs 26 k new", "26", "costs 26", false),
        ("It costs 26bn now", "26", "costs 26", false),
        ("It costs 26 thousand new", "26", "costs 26", false),
        ("It costs 26 million new", "26", "costs 26", false),
        ("It costs 26 Billion now", "26", "costs 26", false),
        ("It costs 26 kg", "26", "costs 26", true),
        ("It costs 26 km", "26", "costs 26", true),
        ("It costs 26 m", "26", "costs 26", true),
        ("It costs 26 thousandths", "26", "costs 26", true),
        // Whole in another place.
        (
            "It costs 26k new. It costs 26 used.",
            "26",
            "costs 26",
            true,
        ),
    ];
    assert_eq!(
        wrongly_read("Ford Puma", &[], &rows).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn test_a_scale_after_a_range_belongs_to_both_ends() {
    let rows = [
        ("It costs 26-30k", "26", "costs 26-30k", false),
        ("It costs 26 to 30k", "26", "costs 26 to 30k", false),
        (
            "It costs 26-30 thousand",
            "26",
            "costs 26-30 thousand",
            false,
        ),
        (
            "It costs \u{a3}26\u{2013}\u{a3}30k",
            "26",
            "costs \u{a3}26",
            false,
        ),
        ("It costs 26-30k", "26", "costs 26", false),
        ("It costs 26 to 30k", "26", "costs 26", false),
        ("It costs 26-30 thousand", "26", "costs 26", false),
        ("It costs 26-30k", "26-30k", "costs 26-30k", true),
        ("It costs 26 to 30k", "26k to 30k", "costs 26 to 30k", true),
        ("It lasts 10-15 years", "10", "lasts 10-15 years", true),
        ("It lasts 10-15 years", "10", "lasts 10", true),
        (
            "It lasts 10 to 15 years",
            "10-15 years",
            "lasts 10 to 15 years",
            true,
        ),
    ];
    assert_eq!(
        wrongly_read("Ford Puma", &[], &rows).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn test_a_line_break_in_the_page_does_not_group_digits() {
    let one = "Seats: 5\n456 litre boot";
    let blank = "Seats: 5\n\n150 hp engine";
    let windows = "Seats: 5\r\n456 litre boot";
    let rows = [
        (one, "5", "Seats: 5", true),
        (one, "456 litre", "456 litre boot", true),
        (blank, "5", "Seats: 5", true),
        (blank, "150 hp", "150 hp engine", true),
        (windows, "456 litre", "456 litre boot", true),
        // A quote across the break reads as the model wrote it.
        ("It costs \u{a3}26\n995", "26995", "\u{a3}26 995", true),
        ("It costs \u{a3}26\n995", "26,995", "\u{a3}26\n995", true),
        // On one line the space still groups.
        ("Seats: 5 456 litre boot", "5", "Seats: 5", false),
    ];
    assert_eq!(
        wrongly_read("Ford Puma", &[], &rows).await,
        Vec::<String>::new()
    );
}

/// The page is read as the quote is: without the characters that nobody sees.
#[tokio::test]
async fn test_a_quote_from_a_page_with_invisible_marks_is_found() {
    let body = "The \u{202a}Ford\u{200e} Puma\u{202c} has a 456\u{200f} litre boot.";
    let reply = json!([answer(0, "456 litre", "Ford Puma has a 456 litre boot")]);
    let model = Scripted::replying(reply).recipe();
    let found = extract_page(&model, "Ford Puma", &[], &[property("boot")], &page(body))
        .await
        .unwrap();
    let found = found[0].as_ref().expect("the quote is on the page");
    assert_eq!(found.quote, "Ford Puma has a 456 litre boot");
}

/// A saved comparison can have values from before such characters were dropped.
#[test]
fn test_values_that_differ_in_invisible_marks_agree() {
    let mut old = ev("456 L", "https://a.com/1");
    old.value = "\u{202a}456\u{200b} L\u{202c}".into();
    let cell = settle(vec![old, ev("456 L", "https://b.com/1")]);
    assert_eq!(cell.state, CellState::Agreed);
}

// --- values in other words -------------------------------------------------

/// The cells of one option with a conflict each, after the model's `reply`.
async fn resolved(reply: Value, values: &[&[(&str, &str)]]) -> Vec<Cell> {
    let mut cells: Vec<Cell> = values.iter().map(|values| cell(values)).collect();
    let properties: Vec<Property> = (0..cells.len()).map(|_| property("Boot")).collect();
    let model = Scripted::replying(reply);
    resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells)
        .await
        .unwrap();
    assert_eq!(model.asks(), 1);
    cells
}

fn cell(values: &[(&str, &str)]) -> Cell {
    let values = values
        .iter()
        .map(|(value, site)| ev(value, &format!("https://{site}/1")));
    settle(values.collect())
}

#[tokio::test]
async fn test_values_that_fit_the_chosen_one_are_no_conflict() {
    let cells = resolved(
        json!([
            {"property": 0, "choice": 1, "same": [0]},
            {"property": 1, "choice": 0, "same": [0, "1", 2]},
            {"property": 2, "choice": 0, "same": [1]},
            {"property": 3, "choice": 0, "same": [1]},
        ]),
        &[
            &[("4-star", "a.com"), ("4/5", "b.com")],
            &[
                ("very comfortable", "a.com"),
                ("a soft ride", "b.com"),
                ("Comfortable", "c.com"),
            ],
            // Both from one site.
            &[("456 litres", "a.com"), ("up to 456 litres", "a.com")],
            &[
                ("456 litres", "a.com"),
                ("up to 456 litres", "b.com"),
                ("410 litres", "c.com"),
            ],
        ],
    )
    .await;
    let states: Vec<_> = cells.iter().map(|c| (c.state, c.chosen)).collect();
    assert_eq!(
        states,
        [
            (CellState::Agreed, Some(1)),
            (CellState::Agreed, Some(0)),
            (CellState::Single, Some(0)),
            (CellState::Conflict, Some(0)),
        ]
    );
    for cell in cells {
        let stored = serde_json::to_string(&cell).unwrap();
        assert_eq!(serde_json::from_str::<Cell>(&stored).unwrap(), cell);
    }
}

/// Numbers of which none is the same are different values, whatever the model
/// says.
#[tokio::test]
async fn test_values_without_a_number_in_common_stay_a_conflict() {
    let values: &[&[(&str, &str)]] = &[
        &[("349 litres", "a.com"), ("475 litres", "b.com")],
        // Each fits the second one, but not each other.
        &[
            ("349 litres", "a.com"),
            ("349 to 475 litres", "b.com"),
            ("475 litres", "c.com"),
        ],
        &[("1,216.50", "a.com"), ("1216.5 GBP", "b.com")],
    ];
    let cells = resolved(
        json!([
            {"property": 0, "choice": 1, "same": [0]},
            {"property": 1, "choice": 1, "same": [0, 2]},
            {"property": 2, "choice": 0, "same": [1]},
        ]),
        values,
    )
    .await;
    let states: Vec<_> = cells.iter().map(|c| (c.state, c.chosen)).collect();
    assert_eq!(
        states,
        [
            (CellState::Conflict, Some(1)),
            (CellState::Conflict, Some(1)),
            (CellState::Agreed, Some(0)),
        ]
    );
}

/// The state of a conflict of `a` and `b` after the model puts them together.
async fn put_together(a: &str, b: &str) -> CellState {
    let values: &[&[(&str, &str)]] = &[&[(a, "a.com"), (b, "b.com")]];
    let reply = json!([{"property": 0, "choice": 0, "same": [1]}]);
    resolved(reply, values).await[0].state
}

#[tokio::test]
async fn test_a_number_in_another_notation_is_the_same_number() {
    let mut wrong = Vec::new();
    for (a, b, state) in [
        ("7.5k", "7,500", CellState::Agreed),
        ("5 million", "5,000,000", CellState::Agreed),
        ("26 thousand", "26,000 GBP", CellState::Agreed),
        ("1 April", "01 April", CellState::Agreed),
        ("1.25 bn", "1,250 million", CellState::Agreed),
        // A bare "m" is million or metres.
        ("5m", "5,000,000", CellState::Agreed),
        ("5m", "5 metres", CellState::Agreed),
        ("0.50", "0.5 GBP", CellState::Agreed),
        ("5-million", "5 million", CellState::Agreed),
        ("5 mn", "5 million", CellState::Agreed),
        ("5mln", "5,000,000", CellState::Agreed),
        ("5-7 mn", "5 million", CellState::Agreed),
        ("5-million", "5 GBP", CellState::Conflict),
        // The name of a form, not a scale.
        ("10-K", "form 10", CellState::Agreed),
        ("7.5k", "7,600", CellState::Conflict),
        ("5 million", "5 thousand", CellState::Conflict),
        ("5 million", "5 GBP", CellState::Conflict),
        ("10 April", "1 April", CellState::Conflict),
        ("-5 degrees", "5 degrees", CellState::Conflict),
    ] {
        let got = put_together(a, b).await;
        if got != state {
            wrong.push(format!("{a} and {b}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn test_an_unusable_list_of_fitting_values_changes_nothing() {
    let values: &[&[(&str, &str)]] = &[&[("firm", "a.com"), ("hard", "b.com")]];
    for same in [
        json!([9]),
        json!([0, -1]),
        json!([0, "x"]),
        json!([0, null]),
        json!("0"),
        json!(0),
        json!({"value": 0}),
        json!(true),
    ] {
        let reply = json!([{"property": 0, "choice": 1, "same": same}]);
        assert_eq!(resolved(reply, values).await, [cell(values[0])], "{same}");
    }
}

#[tokio::test]
async fn test_the_ask_says_what_fits_and_what_to_do_in_doubt() {
    let model = Scripted::replying(json!([]));
    let (properties, mut cells) = mixed_cells();
    resolve_conflicts(&model.recipe(), "Ford Puma", &properties, &mut cells)
        .await
        .unwrap();
    let prompt = model.asked.lock().unwrap().join("");
    for part in ["\"same\"", "in doubt", "4-star", "4/5", "could not both"] {
        assert!(prompt.contains(part), "{part} is missing: {prompt}");
    }
}

/// A file from before cells knew which values belong together.
#[test]
fn test_a_cell_of_an_older_file_reads_as_it_was() {
    let conflict = cell(&[("firm", "a.com"), ("hard", "b.com")]);
    let mut stored = serde_json::to_value(&conflict).unwrap();
    let fields = stored.as_object_mut().unwrap();
    fields.retain(|name, _| ["state", "chosen", "values"].contains(&name.as_str()));
    assert_eq!(serde_json::from_value::<Cell>(stored).unwrap(), conflict);
}

//! Scoring a comparison's cells, ranking its options, and the verdict.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::recipe::compare::{
    BestFor, Cell, CellState, Comparison, Ranked, Reason, Verdict, is_tie, rank, rank_text,
    score_cells, settle, summary_line, write_verdict,
};
use codemason_research::recipe::{
    Alternative, Better, Evidence, Property, RecipePlan, ResearchKind,
};
use codemason_research::{AskModel, NoopObserver, RecipeError, RecipeModel, RunCancel};
use serde_json::{Value, json};

/// Answers each ask with the first rule whose text is in the prompt, and
/// records the prompts.
struct Rulebook {
    rules: Vec<(&'static str, Result<Value, &'static str>)>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl AskModel for Rulebook {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        self.asked.lock().unwrap().push(prompt.to_string());
        let (_, reply) = self
            .rules
            .iter()
            .find(|(text, _)| prompt.contains(text))
            .unwrap_or_else(|| panic!("an unscripted ask: {prompt}"));
        reply
            .clone()
            .map(|reply| reply.to_string())
            .map_err(|e| anyhow::anyhow!(e))
    }
}

impl Rulebook {
    fn new(rules: Vec<(&'static str, Result<Value, &'static str>)>) -> Arc<Self> {
        Arc::new(Self {
            rules,
            asked: Mutex::default(),
        })
    }

    fn recipe(self: &Arc<Self>) -> RecipeModel {
        RecipeModel::new(self.clone(), Arc::new(NoopObserver), RunCancel::new())
    }

    fn prompts(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn ev(value: &str, url: &str) -> Evidence {
    Evidence {
        value: value.into(),
        quote: format!("It has {value} in all."),
        url: url.into(),
        title: "Review".into(),
        site: "a.com".into(),
        published: None,
    }
}

fn plan(alternatives: &[&str], properties: &[(&str, u8)]) -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: "most often recommended".into(),
        alternatives: alternatives
            .iter()
            .map(|name| Alternative {
                name: (*name).into(),
                sites: 0,
                yours: true,
                named_by: Vec::new(),
            })
            .collect(),
        also_seen: Vec::new(),
        item_kind: "car".into(),
        properties: properties
            .iter()
            .map(|(name, weight)| Property {
                name: (*name).into(),
                look_for: format!("the {name}"),
                better: Better::Higher,
                weight: *weight,
            })
            .collect(),
    }
}

/// Puma: 456 l [1], 41 mpg [4]. Niro: 451 l [2], 60 mpg [5]. Juke: 422 l [3]
/// and nothing for the economy.
fn cells() -> Vec<Vec<Cell>> {
    vec![
        vec![
            settle(vec![ev("456 l", "https://a.com/1")]),
            settle(vec![ev("41 mpg", "https://a.com/2")]),
        ],
        vec![
            settle(vec![ev("451 l", "https://a.com/3")]),
            settle(vec![ev("60 mpg", "https://a.com/4")]),
        ],
        vec![settle(vec![ev("422 l", "https://a.com/5")]), settle(vec![])],
    ]
}

fn comparison(scores: Vec<Vec<Option<u8>>>) -> Comparison {
    Comparison {
        version: 1,
        topic: "small SUVs".into(),
        plan: plan(
            &["Ford Puma", "Kia Niro", "Nissan Juke"],
            &[("Boot", 1), ("Economy", 3)],
        ),
        cells: cells(),
        scores,
        verdict: Verdict::default(),
        excluded: Vec::new(),
        notes: Vec::new(),
        window: None,
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    }
}

/// The Puma wins, the Juke has too little.
fn scored() -> Comparison {
    comparison(vec![
        vec![Some(9), Some(8)],
        vec![Some(8), Some(6)],
        vec![Some(5), None],
    ])
}

// --- rank ------------------------------------------------------------------

#[test]
fn test_a_missing_cell_is_left_out_not_scored_zero() {
    let ranked = rank(&[vec![Some(8), None], vec![Some(6), Some(6)]], &[3, 1]);
    assert_eq!(
        (ranked[0].alternative, ranked[0].score, ranked[0].coverage),
        (0, Some(8.0), 0.75)
    );
}

#[test]
fn test_under_half_covered_cannot_win() {
    let ranked = rank(&[vec![Some(10), None], vec![Some(5), Some(5)]], &[1, 3]);
    assert_eq!(ranked[0].alternative, 1);
    assert!(!ranked[1].eligible);
    // Exactly half is enough.
    assert!(rank(&[vec![Some(1), None]], &[2, 2])[0].eligible);
}

#[test]
fn test_no_scores_gives_no_rank_and_no_panic() {
    assert_eq!(rank(&[], &[]), []);
    assert_eq!(rank(&[], &[3]), []);
    let ranked = rank(&[vec![None, None], vec![], vec![None]], &[1, 1]);
    assert_eq!(ranked.len(), 3);
    for (place, option) in ranked.iter().enumerate() {
        assert_eq!(option.alternative, place);
        assert_eq!(option.score, None);
        assert_eq!(option.coverage, 0.0);
        assert!(!option.eligible);
    }
    assert!(!is_tie(&ranked[0], &ranked[1]));
}

#[test]
fn test_odd_tables_rank_without_a_panic() {
    // (what, scores, weights, score and coverage of option 0)
    type Row = (&'static str, Vec<Option<u8>>, Vec<u8>, Option<f64>, f64);
    let rows: Vec<Row> = vec![
        (
            "a score above 10",
            vec![Some(200)],
            vec![2],
            Some(10.0),
            1.0,
        ),
        (
            "more scores than weights",
            vec![Some(4), Some(9)],
            vec![1],
            Some(4.0),
            1.0,
        ),
        (
            "fewer scores than weights",
            vec![Some(4)],
            vec![1, 1],
            Some(4.0),
            0.5,
        ),
        (
            "a weight of 0",
            vec![Some(4), Some(9)],
            vec![0, 5],
            Some(9.0),
            1.0,
        ),
        ("only weights of 0", vec![Some(4)], vec![0], None, 0.0),
        ("no weights", vec![Some(4)], vec![], None, 0.0),
        (
            "large weights",
            vec![Some(10); 300],
            vec![255; 300],
            Some(10.0),
            1.0,
        ),
    ];
    let mut failures = Vec::new();
    for (what, scores, weights, score, coverage) in rows {
        let got = rank(&[scores], &weights).remove(0);
        if (got.score, got.coverage) != (score, coverage) {
            failures.push(format!("{what}: {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn test_equal_to_one_decimal_is_a_tie() {
    let at = |score| Ranked {
        alternative: 0,
        score: Some(score),
        coverage: 1.0,
        eligible: true,
    };
    assert!(is_tie(&at(8.04), &at(7.96)));
    assert!(!is_tie(&at(8.04), &at(8.06)));
    // An option that cannot be recommended ties with none that can.
    let left_out = Ranked {
        eligible: false,
        ..at(8.0)
    };
    assert!(!is_tie(&at(8.0), &left_out));
}

#[test]
fn test_a_tie_is_in_plan_order() {
    // 7.96 against 8.04: the second is higher, but both show 8.0.
    let weights = [96, 4];
    let ranked = rank(&[vec![Some(8), Some(7)], vec![Some(8), Some(9)]], &weights);
    assert!(is_tie(&ranked[0], &ranked[1]));
    assert_eq!(ranked[0].alternative, 0);
    assert_eq!(ranked[0].score_text(), "8.0");
}

// --- score_cells -----------------------------------------------------------

const SCORE_BOOT: &str = "Property: Boot";
const SCORE_ECONOMY: &str = "Property: Economy";

#[tokio::test]
async fn test_each_property_is_scored_once_side_by_side() {
    let model = Rulebook::new(vec![
        // Out of order, as text, rounded, and repeated: the first one counts.
        (
            SCORE_BOOT,
            Ok(json!([
                {"option": 2, "score": "5"}, {"option": 0, "score": 8.6},
                {"option": 1, "score": 8}, {"option": 0, "score": 1}
            ])),
        ),
        // Option 2 has no value here, and there is no option 9.
        (
            SCORE_ECONOMY,
            Ok(json!([
                {"option": 0, "score": 6}, {"option": 1, "score": 10},
                {"option": 2, "score": 10}, {"option": 9, "score": 10}
            ])),
        ),
    ]);
    let plan = scored().plan;
    let (scores, notes) = score_cells(&model.recipe(), "small SUVs", &plan, &cells())
        .await
        .unwrap();
    assert_eq!(
        scores,
        [
            vec![Some(9), Some(6)],
            vec![Some(8), Some(10)],
            vec![Some(5), None]
        ]
    );
    assert!(notes.is_empty(), "{notes:?}");
    let prompts = model.prompts();
    assert_eq!(prompts.len(), 2);
    let boot = prompts.iter().find(|p| p.contains(SCORE_BOOT)).unwrap();
    for value in [
        "0: Ford Puma - 456 l",
        "1: Kia Niro - 451 l",
        "2: Nissan Juke - 422 l",
    ] {
        assert!(boot.contains(value), "{value} is missing: {boot}");
    }
    let economy = prompts.iter().find(|p| p.contains(SCORE_ECONOMY)).unwrap();
    assert!(!economy.contains("Nissan Juke"), "{economy}");
}

#[tokio::test]
async fn test_a_property_nobody_has_is_not_asked_about() {
    let model = Rulebook::new(vec![]);
    let cells = vec![vec![settle(vec![])], vec![]];
    let plan = plan(&["A", "B"], &[("Boot", 1)]);
    let (scores, notes) = score_cells(&model.recipe(), "", &plan, &cells)
        .await
        .unwrap();
    assert_eq!(scores, [[None], [None]]);
    assert!(notes.is_empty(), "{notes:?}");
}

#[tokio::test]
async fn test_a_failed_property_is_unscored_for_all_and_noted() {
    let good = || {
        Ok(json!([
            {"option": 0, "score": 9}, {"option": 1, "score": 8}, {"option": 2, "score": 5}
        ]))
    };
    let bad: Vec<(&str, Result<Value, &'static str>)> = vec![
        ("the call fails", Err("the provider is down")),
        ("an empty list", Ok(json!([]))),
        (
            "scores out of 100",
            Ok(json!([{"option": 0, "score": 85}, {"option": 1, "score": -1}])),
        ),
    ];
    let mut failures = Vec::new();
    for (what, reply) in bad {
        let model = Rulebook::new(vec![(SCORE_BOOT, good()), (SCORE_ECONOMY, reply)]);
        let (scores, notes) = score_cells(&model.recipe(), "", &scored().plan, &cells())
            .await
            .unwrap();
        let expected = [
            vec![Some(9), None],
            vec![Some(8), None],
            vec![Some(5), None],
        ];
        if scores != expected || notes.len() != 1 || !notes[0].contains("Economy") {
            failures.push(format!("{what}: {scores:?} {notes:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_an_option_the_model_leaves_out_is_noted() {
    let model = Rulebook::new(vec![(
        "Property:",
        Ok(json!([{"option": 0, "score": 9}, {"option": 2, "score": 9}])),
    )]);
    let (scores, notes) = score_cells(&model.recipe(), "", &scored().plan, &cells())
        .await
        .unwrap();
    assert_eq!(scores[1], [None, None]);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes[0].contains("Kia Niro") && notes[0].contains("Boot"),
        "{notes:?}"
    );
}

#[tokio::test]
async fn test_scoring_stops_when_every_property_fails_or_the_run_does() {
    let model = Rulebook::new(vec![("Property:", Err("the provider is down"))]);
    let failed = score_cells(&model.recipe(), "", &scored().plan, &cells()).await;
    assert!(
        matches!(failed, Err(RecipeError::Model { .. })),
        "{failed:?}"
    );

    let cancel = RunCancel::new();
    cancel.cancel();
    let stopped = RecipeModel::new(model.clone(), Arc::new(NoopObserver), cancel);
    let got = score_cells(&stopped, "", &scored().plan, &cells()).await;
    assert!(matches!(got, Err(RecipeError::Cancelled)), "{got:?}");
    let got = write_verdict(&stopped, &scored()).await;
    assert!(matches!(got, Err(RecipeError::Cancelled)), "{got:?}");
}

// --- write_verdict ---------------------------------------------------------

const VERDICT: &str = "Write the conclusion";

async fn verdict_of(comparison: &Comparison, reply: Value) -> Verdict {
    let model = Rulebook::new(vec![(VERDICT, Ok(reply))]);
    let (verdict, notes) = write_verdict(&model.recipe(), comparison).await.unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    verdict
}

/// The texts kept of these reasons for the option at `alternative`, each asked
/// about on its own, as `(text, it is kept)`.
async fn judged(
    comparison: &Comparison,
    alternative: usize,
    texts: &[&'static str],
) -> Vec<(&'static str, bool)> {
    let mut judged = Vec::new();
    for text in texts {
        let reply = json!({"reasons": [{"alternative": alternative, "reason": text}]});
        let model = Rulebook::new(vec![(VERDICT, Ok(reply))]);
        let (verdict, notes) = write_verdict(&model.recipe(), comparison).await.unwrap();
        let kept = verdict.reasons == [reason(alternative, text)];
        assert!(kept || verdict.reasons.is_empty(), "{:?}", verdict.reasons);
        // A loss of everything is always owned up to.
        assert_eq!(notes.len(), usize::from(!kept), "{text}: {notes:?}");
        judged.push((*text, kept));
    }
    judged
}

fn reason(alternative: usize, text: &str) -> Reason {
    Reason {
        alternative,
        text: text.into(),
    }
}

/// The names of `scored`, with `name` in place of the second option.
fn against(name: &str) -> Comparison {
    let mut comparison = scored();
    comparison.plan.alternatives[1].name = name.into();
    comparison.plan.alternatives[1].yours = false;
    comparison
}

#[tokio::test]
async fn test_the_verdict_is_kept_and_its_prompt_has_the_facts() {
    let model = Rulebook::new(vec![(
        VERDICT,
        Ok(json!({
            "reasons": [
                {"alternative": 0, "reason": "The boot holds 456 l [1]."},
                {"alternative": "0", "reason": "The Puma does 41 mpg."}
            ],
            "best_for": [{"need": "economy", "option": 1}],
            "options": [
                {"option": 1, "pros": ["60 mpg [5]"], "cons": ["Smaller than the Ford Puma's 456 l"]},
                {"option": 0, "pros": ["The largest boot [#1]"], "cons": []},
                {"option": 7, "pros": ["No such option"], "cons": []}
            ]
        })),
    )]);
    let (verdict, notes) = write_verdict(&model.recipe(), &scored()).await.unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(
        verdict.reasons,
        [
            reason(0, "The boot holds 456 l [1]."),
            reason(0, "The Puma does 41 mpg.")
        ]
    );
    assert_eq!(
        verdict.best_for,
        [BestFor {
            need: "economy".into(),
            alternative: 1
        }]
    );
    assert_eq!(verdict.pros_cons.len(), 3);
    assert_eq!(verdict.pros_cons[0].pros, ["The largest boot [#1]"]);
    assert_eq!(verdict.pros_cons[1].pros, ["60 mpg [5]"]);
    assert_eq!(
        verdict.pros_cons[1].cons,
        ["Smaller than the Ford Puma's 456 l"]
    );
    assert_eq!(verdict.pros_cons[2].pros, [""; 0]);
    let prompt = &model.prompts()[0];
    // Numbered down the table: Boot of each option, then Economy.
    for fact in [
        "8.3",
        "100%",
        "25%",
        "456 l [1]",
        "451 l [2]",
        "60 mpg [5]",
        "[5] Review",
        "already states which option is at the top",
        "Do not start it with \"It\", and do not mention other options",
    ] {
        assert!(prompt.contains(fact), "{fact} is missing: {prompt}");
    }
}

/// [`scored`], with an option seen but not picked and one taken off the list.
fn scored_with_others() -> Comparison {
    let mut comparison = scored();
    let others = plan(&["MG ZS", "Skoda Kamiq", "Ford Kuga"], &[]).alternatives;
    let [mg, kamiq, kuga] = others.try_into().unwrap();
    comparison.plan.also_seen = vec![mg, kuga];
    comparison.excluded = vec![kamiq];
    comparison
}

#[tokio::test]
async fn test_a_reason_must_be_for_the_top_option() {
    let reply = json!({"reasons": [
        {"alternative": 1, "reason": "Cheap to run."},
        {"alternative": 9, "reason": "No such option."},
        {"alternative": null, "reason": "For no option."},
        {"reason": "Also for none."},
        {"alternative": 0},
        {"alternative": 0, "reason": "  "},
        {"alternative": 0, "reason": " Roomy. "},
    ]});
    let got = verdict_of(&scored(), reply).await;
    assert_eq!(got.reasons, [reason(0, "Roomy.")]);
}

#[tokio::test]
async fn test_at_most_four_reasons_are_kept_and_each_is_judged_alone() {
    let texts = [
        "Cheap.",
        "The Kia Niro tows more.",
        "Roomy.",
        "Holds 500 l.",
        "Quiet.",
        "Solid.",
        "A fifth.",
    ];
    let reasons: Vec<Value> = texts
        .iter()
        .map(|text| json!({"alternative": 0, "reason": text}))
        .collect();
    let got = verdict_of(&scored(), json!({"reasons": reasons})).await;
    let kept: Vec<&str> = got.reasons.iter().map(|r| &*r.text).collect();
    assert_eq!(kept, ["Cheap.", "Roomy.", "Quiet.", "Solid."]);
}

#[tokio::test]
async fn test_a_reason_that_does_not_hold_up_is_dropped() {
    let dropped = [
        // The full name of another option, listed, seen or taken off the list.
        "Buy the Kia Niro.",
        "The Ford Puma is behind the Kia Niro, which wins.",
        "Choose the MG ZS over the Ford Puma.",
        // A word of one.
        "The Niro is a better buy than the Ford Puma.",
        "The NIRO's range is better.",
        "Choose the Kamiq.",
        "The Kuga is larger.",
        "The ZS is a better buy than the Ford Puma.",
        // Advice against the option.
        "Do not buy the Ford Puma.",
        "Don't choose the Puma.",
        "Don\u{2019}t pick this one.",
        "Never buy a Ford Puma.",
        "You should avoid buying it.",
        "Never consider it.",
        "Do not get one.",
        "Avoid the Ford Puma.",
        "Avoid the Puma.",
        "Take a larger car instead of the Ford Puma.",
        "Take a larger car rather than the Puma.",
        // Sources and numbers.
        "Won an award [99].",
        "Holds 500 l.",
        "Holds 456 l [4].",
        "At 8.3 out of 10, the Ford Puma leads.",
        // Whole, also when only a part is wrong.
        "The boot is large. The Kia Niro tows more.",
        "The boot is large. Won an award [99].",
    ];
    let kept = [
        "It is the best of them.",
        "It is roomier than most rivals.",
        "Its boot is the largest here.",
        "Take the Ford Puma rather than a larger car.",
        "The Ford Puma is the one to buy.",
        "The Puma never feels cramped.",
        "You avoid the usual parking trouble.",
        "Parts do not cost much.",
        "Holds 456 l [1].",
        "A real Ford.",
    ];
    let comparison = scored_with_others();
    let mut failures = judged(&comparison, 0, &dropped).await;
    failures.retain(|(_, kept)| *kept);
    let mut lost = judged(&comparison, 0, &kept).await;
    lost.retain(|(_, kept)| !*kept);
    failures.extend(lost);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_short_name_stands_for_its_option_and_a_common_word_does_not() {
    // (another option, reasons that name it, reasons that do not)
    type Row = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    );
    let rows: &[Row] = &[
        (
            "MG ZS",
            &[
                "The ZS is a better buy than the Ford Puma.",
                "ZS buyers get more.",
            ],
            &["Nothing else here lasts as long."],
        ),
        (
            "Mazda CX-30",
            &[
                "The CX-30 beats the Ford Puma.",
                "The CX 30's boot is larger.",
                "CX-30 wins.",
            ],
            &["The boot is the largest."],
        ),
        (
            "Peugeot 3008",
            &["The 3008 has the larger boot."],
            &["Roomy."],
        ),
        (
            "Kia EV6",
            &["The EV6 is faster.", "EV6 owners pay less."],
            &["Fast."],
        ),
        (
            "Apple iPhone",
            &["iPhone owners pay less."],
            &["Any phone fits."],
        ),
        (
            "Microsoft Defender for Business",
            &["Defender is better.", "The Defender is better."],
            &["Good for a small business, and a defender for each device."],
        ),
        (
            "Tesla Model Y",
            &["The Model Y is faster.", "The Tesla is faster."],
            &["The model with the largest boot."],
        ),
        (
            "The Economist",
            &["The Economist is better."],
            &["The largest boot of The Seven, says one economist."],
        ),
        (
            "Range Rover Evoque",
            &["The Evoque is larger."],
            &["Range is better than average.", "The range is long."],
        ),
        (
            "Smart #1",
            &["The Smart #1 is smaller.", "The Smart is smaller."],
            &["Smart money goes on this boot.", "A smart choice in town."],
        ),
        (
            "Motorola Edge 60",
            &["The Edge 60 is lighter."],
            &["This one has the edge on space.", "Does 60 mpg."],
        ),
        (
            "Visual Basic",
            &["The Visual editor is better."],
            &["Basic controls, with a clear visual layout."],
        ),
    ];
    let mut failures = Vec::new();
    for (name, naming, ordinary) in rows {
        let mut listed = against(name);
        listed.cells[0][1] = settle(vec![ev("60 mpg", "https://a.com/2")]);
        // The same when it was only seen.
        let mut seen = listed.clone();
        seen.plan.also_seen = vec![seen.plan.alternatives[1].clone()];
        seen.plan.alternatives[1].name = "Other".into();
        for comparison in [&listed, &seen] {
            for (text, kept) in judged(comparison, 0, naming).await {
                // It opens the sentence, as any word could.
                let opens = text.starts_with("Defender");
                if kept != opens {
                    failures.push(format!("{name}: {text:?} is kept: {kept}"));
                }
            }
            for (text, kept) in judged(comparison, 0, ordinary).await {
                if !kept {
                    failures.push(format!("{name}: {text:?} is lost"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_rival_named_by_its_first_words_or_its_last_is_found() {
    // (the top option, another option, the reason, it is kept)
    let rows = [
        // The rival opens the sentence, and the top option comes after it.
        (
            "Ford Puma",
            "Kia Niro",
            "Niro is a better buy than the Ford Puma.",
            false,
        ),
        ("Ford Puma", "Kia Niro", "Niro beats the Puma.", false),
        (
            "Ford Puma",
            "Kia Niro",
            "Kia offers a longer warranty than Ford.",
            false,
        ),
        (
            "Slack",
            "Microsoft Teams",
            "Teams is a better choice than Slack.",
            false,
        ),
        (
            "Google Pixel 9a",
            "Samsung Galaxy A56 5G",
            "Samsung offers longer support than Google.",
            false,
        ),
        // The end of its name, in words and numbers that mean little alone.
        (
            "Tesla Model Y",
            "Tesla Model 3",
            "The Model 3 is a better buy than the Model Y.",
            false,
        ),
        (
            "Tesla Model Y",
            "Tesla Model 3",
            "The Model 3 is cheaper.",
            false,
        ),
        (
            "Tesla Model Y",
            "Tesla Model 3",
            "Model 3 is cheaper.",
            false,
        ),
        (
            "Ford Puma",
            "Motorola Edge 60",
            "The Edge 60 is lighter.",
            false,
        ),
        (
            "Tesla Model Y",
            "Tesla Model 3",
            "Covered for 3 years.",
            true,
        ),
        (
            "Tesla Model Y",
            "Tesla Model 3",
            "The Model Y is quiet.",
            true,
        ),
        ("Ford Puma", "Motorola Edge 60", "Does 60 mpg.", true),
        // An end that the top option has too.
        (
            "Tesla Model 3 Performance",
            "Tesla Model 3",
            "The Model 3 is quiet.",
            true,
        ),
        // A common word opens the sentence, and the top option is not in it.
        ("Ford Puma", "Range Rover Evoque", "Range is long.", true),
        ("Ford Puma", "Smart #1", "Smart money buys it.", true),
        ("Ford Puma", "Visual Basic", "Basic controls.", true),
        (
            "Ford Puma",
            "Microsoft Defender for Business",
            "Defender is better.",
            true,
        ),
    ];
    let mut failures = Vec::new();
    for (top, other, text, kept) in rows {
        let mut comparison = against(other);
        comparison.plan.alternatives[0].name = top.into();
        comparison.cells[0][0] = settle(vec![ev("3 years", "https://a.com/1")]);
        comparison.cells[0][1] = settle(vec![ev("60 mpg", "https://a.com/2")]);
        if judged(&comparison, 0, &[text]).await != [(text, kept)] {
            failures.push(format!("{top}, {other}: {text:?} is kept: {}", !kept));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_word_in_a_value_of_the_option_stands_for_no_other() {
    // (the value, its quote, the option it is of, the reason, it is kept)
    let rows = [
        ("5G", "It has 5G.", 0, "Supports 5G.", true),
        ("LTE and 5G", "LTE and 5G", 0, "Supports 5G.", true),
        ("5G", "It has 5G.", 0, "The A56 is lighter.", false),
        // Only the quote has it, or another option.
        ("yes", "It has 5G.", 0, "Supports 5G.", false),
        ("5G", "It has 5G.", 1, "Supports 5G.", false),
    ];
    let mut failures = Vec::new();
    for (value, quote, of, text, kept) in rows {
        let mut comparison = against("Samsung Galaxy A56 5G");
        let mut found = ev(value, "https://a.com/9");
        found.quote = quote.into();
        comparison.cells[of][0] = settle(vec![found]);
        if judged(&comparison, 0, &[text]).await != [(text, kept)] {
            failures.push(format!("{value:?} of {of}: {text:?} is kept: {}", !kept));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_rival_in_a_value_of_the_option_is_still_a_rival() {
    // (the top option, its value, another option, the reason, it is kept)
    let apps = "Microsoft Teams, Google Drive";
    let rows = [
        (
            "Slack",
            apps,
            "Microsoft Teams",
            "Teams is a better choice than Slack.",
            false,
        ),
        (
            "Slack",
            apps,
            "Microsoft Teams",
            "Choose Teams over Slack.",
            false,
        ),
        (
            "Ford Puma",
            "Kia platform",
            "Kia Niro",
            "The Puma costs less to run than a Kia.",
            false,
        ),
        // The edge that is left: "EV6" is written like "5G", so in a value it
        // is taken for a common word. The full name still counts.
        (
            "Ford Puma",
            "Kia EV6 motor",
            "Kia EV6",
            "The EV6 is faster.",
            true,
        ),
        (
            "Ford Puma",
            "Kia EV6 motor",
            "Kia EV6",
            "The Kia EV6 is faster.",
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (top, value, other, text, kept) in rows {
        let mut comparison = against(other);
        comparison.plan.alternatives[0].name = top.into();
        comparison.cells[0][0] = settle(vec![ev(value, "https://a.com/9")]);
        if judged(&comparison, 0, &[text]).await != [(text, kept)] {
            failures.push(format!("{top}, {other}: {text:?} is kept: {}", !kept));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_word_of_the_topic_or_a_property_stands_for_no_option() {
    // (topic, the second option, the user named it, the reason, it is kept)
    let rows = [
        (
            "Electric cars",
            "Kia Electric",
            false,
            "A good Electric car.",
            true,
        ),
        (
            "Electric cars",
            "Kia Electric",
            true,
            "The Electric is better.",
            false,
        ),
        ("small SUVs", "Kia Boot", false, "The largest Boot.", true),
        ("small SUVs", "Ford Kuga", false, "A real Ford.", true),
        // A short word counts too, although this one is also a kind of car.
        (
            "small SUVs",
            "Kia EV 6",
            false,
            "A good EV is quiet.",
            false,
        ),
        (
            "Ford Puma or Kia Niro",
            "Kia Niro",
            true,
            "The Niro is better.",
            false,
        ),
        (
            "Nissan Juke and Qashqai",
            "Nissan Qashqai",
            true,
            "The Qashqai is better.",
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (topic, name, yours, text, kept) in rows {
        let mut comparison = against(name);
        comparison.topic = topic.into();
        comparison.plan.alternatives[1].yours = yours;
        if judged(&comparison, 0, &[text]).await != [(text, kept)] {
            failures.push(format!("{topic:?}, {name:?}: {text:?} is kept: {}", !kept));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_the_top_options_own_name_is_read_with_care() {
    let rows = [
        // (the top option, the reason, it is kept)
        ("Go", "Do not choose Go for this.", false),
        ("Go", "Avoid Go here.", false),
        ("C++", "Avoid C++ here.", false),
        ("C++", "Fast.", true),
        ("Kia Ceed", "The Kia is quiet.", true),
        // The number is part of its own name, also of a short form.
        ("Kia EV6", "The EV6 is quiet.", true),
        ("Motorola Edge 60", "The Edge 60 is light.", true),
        ("Motorola Edge 60", "Lasts 60 hours.", false),
    ];
    let mut failures = Vec::new();
    for (name, text, kept) in rows {
        let mut comparison = scored();
        comparison.plan.alternatives[0].name = name.into();
        if judged(&comparison, 0, &[text]).await != [(text, kept)] {
            failures.push(format!("{name}: {text:?} is kept: {}", !kept));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_an_option_put_back_on_the_list_is_no_rival_of_itself() {
    let mut comparison = scored();
    comparison.excluded = plan(&["ford puma"], &[]).alternatives;
    let text = "The Ford Puma is roomy.";
    assert_eq!(judged(&comparison, 0, &[text]).await, [(text, true)]);
}

#[tokio::test]
async fn test_a_name_inside_a_longer_one_is_not_the_shorter_option() {
    let mut comparison = scored();
    comparison.plan.alternatives[0].name = "Golf".into();
    comparison.plan.alternatives[1].name = "Golf GTI".into();
    let text = "Buy the Golf GTI.";
    assert_eq!(judged(&comparison, 0, &[text]).await, [(text, false)]);
    comparison.plan.alternatives.swap(0, 1);
    assert_eq!(judged(&comparison, 0, &[text]).await, [(text, true)]);
}

#[tokio::test]
async fn test_a_tie_has_reasons_for_each_option_at_the_top() {
    let tied = comparison(vec![
        vec![Some(8), Some(8)],
        vec![Some(8), Some(8)],
        vec![Some(5), None],
    ]);
    let reply = json!({"reasons": [
        {"alternative": 1, "reason": "The Niro does 60 mpg [5]."},
        {"alternative": 0, "reason": "The Puma holds 456 l."},
        // About the other one, in full and in short.
        {"alternative": 0, "reason": "Not as frugal as the Kia Niro."},
        {"alternative": 1, "reason": "The Puma is cheaper."},
        // The number of the other one.
        {"alternative": 0, "reason": "Does 60 mpg."},
        {"alternative": 2, "reason": "Cheap."},
    ]});
    let got = verdict_of(&tied, reply).await;
    assert_eq!(
        got.reasons,
        [
            reason(1, "The Niro does 60 mpg [5]."),
            reason(0, "The Puma holds 456 l.")
        ]
    );
}

#[tokio::test]
async fn test_only_a_loss_of_all_reasons_is_noted() {
    let of = |alternative: usize, text: &str| json!({"alternative": alternative, "reason": text});
    // (the reasons, how many notes)
    let rows = [
        (json!([]), 0),
        (json!([of(0, " ")]), 0),
        (json!([of(0, "Roomy."), of(0, "Holds 500 l.")]), 0),
        (json!([of(0, "Holds 500 l.")]), 1),
        (json!([of(1, "Cheap."), of(0, "The Niro is better.")]), 1),
    ];
    let mut failures = Vec::new();
    for (reasons, expected) in rows {
        let reply = json!({"reasons": reasons});
        let model = Rulebook::new(vec![(VERDICT, Ok(reply))]);
        let (_, notes) = write_verdict(&model.recipe(), &scored()).await.unwrap();
        if notes.len() != expected {
            failures.push(format!("{reasons}: {notes:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_reply_in_the_old_shape_gives_no_reasons() {
    let old = json!({"recommendation": "Buy the Kia Niro.", "best_for": [], "options": []});
    let model = Rulebook::new(vec![(VERDICT, Ok(old))]);
    let (verdict, notes) = write_verdict(&model.recipe(), &scored()).await.unwrap();
    assert_eq!(verdict.reasons, []);
    assert_eq!(notes.len(), 1, "{notes:?}");
    // It was asked for once more.
    assert_eq!(model.prompts().len(), 2);
}

#[tokio::test]
async fn test_without_an_eligible_option_the_model_recommends_nothing() {
    let nothing = comparison(vec![vec![Some(9), None], vec![Some(9), None], vec![]]);
    let reply = json!({
        "reasons": [{"alternative": 0, "reason": "Roomy."}],
        "best_for": [{"need": "space", "option": 0}],
        "options": [{"option": 0, "pros": ["A large boot"], "cons": []}],
    });
    let got = verdict_of(&nothing, reply).await;
    assert!(got.reasons.is_empty(), "{got:?}");
    assert!(got.best_for.is_empty(), "{got:?}");
    assert_eq!(got.pros_cons[0].pros, ["A large boot"]);
}

#[tokio::test]
async fn test_best_for_keeps_three_usable_picks() {
    let pick = |need: &str, option: Value| json!({"need": need, "option": option});
    let reply = json!({
        "reasons": [],
        "best_for": [
            pick("no such option", json!(3)), pick("too little found", json!(2)),
            pick("", json!(1)), pick("a wrong source [99]", json!(1)),
            pick("economy", json!("1")), pick("space", json!(0)),
            pick("price", json!(1)), pick("a fourth", json!(1)),
        ],
    });
    let got = verdict_of(&scored(), reply).await;
    let needs: Vec<(&str, usize)> = got
        .best_for
        .iter()
        .map(|b| (&*b.need, b.alternative))
        .collect();
    assert_eq!(needs, [("economy", 1), ("space", 0), ("price", 1)]);
}

#[tokio::test]
async fn test_unsupported_sentences_are_dropped() {
    // A pro of the Ford Puma, and what is left of it.
    let rows = [
        ("Roomy [1].", "Roomy [1]."),
        ("Roomy [99].", ""),
        ("Roomy [0].", ""),
        ("Roomy [1, 99].", ""),
        ("Roomy [1-3].", "Roomy [1-3]."),
        ("Roomy [4-9].", ""),
        ("Roomy [99999999999999999999999].", ""),
        ("Roomy. [99] Cheap to run.", "Cheap to run."),
        ("Holds 456 l [1].", "Holds 456 l [1]."),
        // 456 is on source 1, not on source 4.
        ("Holds 456 l [4].", ""),
        ("Holds 500 l.", ""),
        // The Kia's own number, without and with its name.
        ("Does 60 mpg.", ""),
        (
            "Does less than the 60 mpg of the Kia Niro.",
            "Does less than the 60 mpg of the Kia Niro.",
        ),
        // One sentence, whatever its points.
        ("Good value, approx. 500 l of boot.", ""),
        ("Cheap. Holds 500 l! Quiet?", "Cheap. Quiet?"),
    ];
    let mut failures = Vec::new();
    for (pro, kept) in rows {
        let reply = json!({
            "reasons": [],
            "options": [{"option": 0, "pros": [pro], "cons": [pro]}],
        });
        let got = verdict_of(&scored(), reply).await;
        let expected: Vec<&str> = Some(kept)
            .filter(|kept| !kept.is_empty())
            .into_iter()
            .collect();
        if got.pros_cons[0].pros != expected || got.pros_cons[0].cons != expected {
            failures.push(format!("{pro:?}: {:?}", got.pros_cons[0]));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_failed_verdict_has_no_reasons_and_a_note() {
    let model = Rulebook::new(vec![(VERDICT, Err("the provider is down"))]);
    let (verdict, notes) = write_verdict(&model.recipe(), &scored()).await.unwrap();
    assert_eq!(verdict.reasons, []);
    assert_eq!(verdict.best_for, []);
    assert_eq!(verdict.pros_cons.len(), 3);
    assert_eq!(notes.len(), 1, "{notes:?}");
}

#[tokio::test]
async fn test_a_misshapen_comparison_gets_a_verdict_without_a_panic() {
    let mut odd = scored();
    odd.cells.pop();
    odd.cells[0].push(settle(vec![ev("extra", "https://a.com/9")]));
    odd.cells[1][0] = Cell {
        state: CellState::Agreed,
        chosen: Some(7),
        values: Vec::new(),
        together: Vec::new(),
    };
    odd.scores.push(vec![Some(10), Some(10), Some(10)]);
    odd.scores[1].clear();
    let got = verdict_of(
        &odd,
        json!({"reasons": [{"alternative": 0, "reason": "Roomy."}]}),
    )
    .await;
    assert_eq!(got.reasons, [reason(0, "Roomy.")]);
}

// --- the line of a finished comparison -------------------------------------

#[test]
fn test_the_finished_line_names_the_best_and_the_next() {
    let puma = Some(9);
    // (what, scores, line)
    let rows = [
        (
            "a winner; the Juke has too little to be recommended",
            vec![
                vec![puma, Some(8)],
                vec![Some(8), Some(6)],
                vec![Some(5), None],
            ],
            "Best: Ford Puma, 8.3 of 10. Next: Kia Niro, 6.5",
        ),
        (
            "a tie for first place",
            vec![vec![Some(8); 2], vec![Some(8); 2], vec![Some(7); 2]],
            "Best: Ford Puma and Kia Niro, 8.0 of 10 each. Next: Nissan Juke, 7.0",
        ),
        (
            "all three tie",
            vec![vec![Some(8); 2]; 3],
            "Best: Ford Puma, Kia Niro and Nissan Juke, 8.0 of 10 each",
        ),
        (
            "a tie for the next place",
            vec![vec![Some(9); 2], vec![Some(7); 2], vec![Some(7); 2]],
            "Best: Ford Puma, 9.0 of 10. Next: Kia Niro and Nissan Juke, 7.0",
        ),
        (
            "one ranked",
            vec![vec![Some(8); 2], vec![None; 2], vec![None; 2]],
            "Best: Ford Puma, 8.0 of 10",
        ),
        (
            "one with too little found has the highest score",
            vec![vec![Some(8); 2], vec![Some(10), None], vec![None; 2]],
            "Best of those with enough found: Ford Puma, 8.0 of 10",
        ),
        (
            "too little for each",
            vec![vec![Some(8), None], vec![None; 2], vec![None; 2]],
            "No recommendation: too little was found",
        ),
        (
            "none ranked",
            vec![vec![None; 2]; 3],
            "No recommendation: no value could be scored",
        ),
    ];
    for (what, scores, line) in rows {
        assert_eq!(summary_line(&comparison(scores)), line, "{what}");
    }
}

#[test]
fn test_a_shared_place_looks_shared() {
    let scores = [
        vec![Some(8)],
        vec![Some(9)],
        vec![Some(8)],
        vec![None],
        vec![Some(2)],
    ];
    let ranked = rank(&scores, &[3]);
    let places: Vec<String> = (0..ranked.len()).map(|at| rank_text(&ranked, at)).collect();
    assert_eq!(places, ["1", "2=", "2=", "4", "-"]);
    assert_eq!(rank_text(&ranked, 5), "-", "there is no such place");
}

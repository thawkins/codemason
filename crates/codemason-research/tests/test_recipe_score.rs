//! Scoring a comparison's cells, ranking its options, and the verdict.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::recipe::compare::{
    BestFor, Cell, CellState, Comparison, Ranked, Verdict, is_tie, rank, score_cells, settle,
    write_verdict,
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

const VERDICT: &str = "Write the recommendation";
const PLAIN: &str = "Ford Puma scores highest, with 8.3 out of 10.";

async fn verdict_of(comparison: &Comparison, reply: Value) -> Verdict {
    let model = Rulebook::new(vec![(VERDICT, Ok(reply))]);
    let (verdict, notes) = write_verdict(&model.recipe(), comparison).await.unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    verdict
}

#[tokio::test]
async fn test_the_verdict_is_kept_and_its_prompt_has_the_facts() {
    let model = Rulebook::new(vec![(
        VERDICT,
        Ok(json!({
            "recommendation": "Choose the Ford Puma. It holds 456 l [1].",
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
        verdict.recommendation,
        "Choose the Ford Puma. It holds 456 l [1]."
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
    ] {
        assert!(prompt.contains(fact), "{fact} is missing: {prompt}");
    }
}

#[tokio::test]
async fn test_the_ranking_is_not_the_models_to_change() {
    let rows = [
        // (the model's text, what is kept)
        ("Buy the Kia Niro.", PLAIN),
        ("The Ford Puma is behind the Kia Niro, which wins.", PLAIN),
        // The report states the winner before it, so it need not be named.
        ("It is the best of them.", "It is the best of them."),
        ("", PLAIN),
        (
            "The Ford Puma is the one to buy. The Kia Niro is better, though.",
            "The Ford Puma is the one to buy.",
        ),
    ];
    let mut failures = Vec::new();
    for (text, kept) in rows {
        let got = verdict_of(&scored(), json!({"recommendation": text})).await;
        if got.recommendation != kept {
            failures.push(format!("{text:?}: {:?}", got.recommendation));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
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
async fn test_the_recommendation_cannot_contradict_the_ranking() {
    let rows = [
        // (the model's text, what is kept of it; "" for nothing)
        ("The Niro is a better buy than the Ford Puma.", ""),
        ("The NIRO's range is better.", ""),
        ("Choose the MG ZS over the Ford Puma.", ""),
        ("Choose the Kamiq.", ""),
        ("The Kuga is larger.", ""),
        ("Do not buy the Ford Puma.", ""),
        ("Don't choose the Puma.", ""),
        ("Don\u{2019}t choose the Puma.", ""),
        ("Avoid the Ford Puma.", ""),
        ("Never buy a Ford Puma.", ""),
        ("The Ford Puma is one to avoid.", ""),
        ("Take a larger car instead of the Ford Puma.", ""),
        ("Take a larger car rather than the Puma.", ""),
        (
            "It is roomier than most rivals.",
            "It is roomier than most rivals.",
        ),
        (
            "Its boot is the largest here.",
            "Its boot is the largest here.",
        ),
        (
            "Take the Ford Puma rather than a larger car.",
            "Take the Ford Puma rather than a larger car.",
        ),
        // What follows a dropped sentence can be about its option.
        (
            "The Kia Niro tows more. It is the better car for towing.",
            "",
        ),
        (
            "The Kia Niro tows more. It is better. Cheap too. The Puma is roomy. It is quiet.",
            "The Puma is roomy. It is quiet.",
        ),
        ("Roomy. It won an award [99]. It is quiet.", "Roomy."),
        ("Do not buy the Ford Puma. It is noisy.", ""),
        // About the winner alone, and only its number is not backed.
        (
            "At 8.3 out of 10, the Ford Puma leads. Its boot is the largest here.",
            "Its boot is the largest here.",
        ),
    ];
    let mut failures = Vec::new();
    for (text, kept) in rows {
        let got = verdict_of(&scored_with_others(), json!({"recommendation": text})).await;
        let kept = if kept.is_empty() { PLAIN } else { kept };
        if got.recommendation != kept {
            failures.push(format!("{text:?}: {:?}", got.recommendation));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_only_a_distinctive_word_stands_for_an_option() {
    // (topic, the second option, the user named it, the text, it is kept)
    let rows = [
        (
            "electric cars",
            "Kia Electric",
            false,
            "The best electric car.",
            true,
        ),
        (
            "small SUVs",
            "Kia Boot",
            false,
            "It has the largest boot.",
            true,
        ),
        ("small SUVs", "Ford Kuga", false, "A real Ford.", true),
        ("small SUVs", "Kia EV 6", false, "A good EV is quiet.", true),
        // The topic names it, so its word there is no common word.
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
        let mut comparison = scored();
        comparison.topic = topic.into();
        comparison.plan.alternatives[1].name = name.into();
        comparison.plan.alternatives[1].yours = yours;
        let got = verdict_of(&comparison, json!({"recommendation": text})).await;
        if (got.recommendation == text) != kept {
            failures.push(format!("{topic:?}, {name:?}: {:?}", got.recommendation));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_a_shared_or_short_top_name_is_read_with_care() {
    let rows = [
        // (the top option, the text, what is kept of it; "" for nothing)
        (
            "Kia Ceed",
            "The Kia Niro tows more. The Kia is quiet too.",
            "",
        ),
        (
            "Kia Ceed",
            "The Kia Niro tows more. The Ceed is quiet.",
            "The Ceed is quiet.",
        ),
        ("Go", "Do not use Go for this.", ""),
        ("C++", "Avoid C++ here.", ""),
        ("C++", "It is fast.", "It is fast."),
    ];
    let mut failures = Vec::new();
    for (name, text, kept) in rows {
        let mut comparison = scored();
        comparison.plan.alternatives[0].name = name.into();
        let got = verdict_of(&comparison, json!({"recommendation": text})).await;
        let standing = format!("{name} scores highest, with 8.3 out of 10.");
        let kept = if kept.is_empty() { &standing } else { kept };
        if got.recommendation != kept {
            failures.push(format!("{name}, {text:?}: {:?}", got.recommendation));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn test_an_option_put_back_on_the_list_is_no_rival_of_itself() {
    let mut comparison = scored();
    comparison.excluded = plan(&["ford puma"], &[]).alternatives;
    let text = "The Ford Puma is roomy.";
    let got = verdict_of(&comparison, json!({"recommendation": text})).await;
    assert_eq!(got.recommendation, text);
}

#[tokio::test]
async fn test_a_name_inside_a_longer_one_is_not_the_shorter_option() {
    let mut comparison = scored();
    comparison.plan.alternatives[0].name = "Golf".into();
    comparison.plan.alternatives[1].name = "Golf GTI".into();
    let got = verdict_of(&comparison, json!({"recommendation": "Buy the Golf GTI."})).await;
    assert!(
        got.recommendation.starts_with("Golf scores highest"),
        "{got:?}"
    );
    comparison.plan.alternatives.swap(0, 1);
    let got = verdict_of(&comparison, json!({"recommendation": "Buy the Golf GTI."})).await;
    assert_eq!(got.recommendation, "Buy the Golf GTI.");
}

#[tokio::test]
async fn test_a_tie_must_name_all_that_share_the_top() {
    let tied = comparison(vec![
        vec![Some(8), Some(8)],
        vec![Some(8), Some(8)],
        vec![Some(5), None],
    ]);
    let both = "Take the Ford Puma for space or the Kia Niro for economy.";
    let got = verdict_of(&tied, json!({"recommendation": both})).await;
    assert_eq!(got.recommendation, both);
    let got = verdict_of(&tied, json!({"recommendation": "Take the Ford Puma."})).await;
    assert_eq!(
        got.recommendation,
        "Ford Puma and Kia Niro are tied at the top, with 8.0 out of 10 each."
    );
    // Naming none of them prefers none. After a dropped sentence it is not
    // clear which of the two is meant.
    let got = verdict_of(&tied, json!({"recommendation": "Both are roomy."})).await;
    assert_eq!(got.recommendation, "Both are roomy.");
    let text = "Both are roomy. The Kia Niro does 99 mpg. It is quiet.";
    let got = verdict_of(&tied, json!({"recommendation": text})).await;
    assert_eq!(got.recommendation, "Both are roomy.");
}

#[tokio::test]
async fn test_without_an_eligible_option_the_model_recommends_nothing() {
    let nothing = comparison(vec![vec![Some(9), None], vec![Some(9), None], vec![]]);
    let reply = json!({
        "recommendation": "Buy the Ford Puma.",
        "best_for": [{"need": "space", "option": 0}],
        "options": [{"option": 0, "pros": ["A large boot"], "cons": []}],
    });
    let got = verdict_of(&nothing, reply).await;
    assert!(
        got.recommendation.starts_with("There is no recommendation"),
        "{got:?}"
    );
    assert!(got.best_for.is_empty(), "{got:?}");
    assert_eq!(got.pros_cons[0].pros, ["A large boot"]);
}

#[tokio::test]
async fn test_best_for_keeps_three_usable_picks() {
    let pick = |need: &str, option: Value| json!({"need": need, "option": option});
    let reply = json!({
        "recommendation": "Buy the Ford Puma.",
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
            "recommendation": "Buy the Ford Puma.",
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
async fn test_a_failed_verdict_is_a_plain_sentence_and_a_note() {
    let model = Rulebook::new(vec![(VERDICT, Err("the provider is down"))]);
    let (verdict, notes) = write_verdict(&model.recipe(), &scored()).await.unwrap();
    assert_eq!(verdict.recommendation, PLAIN);
    assert_eq!(verdict.best_for, []);
    assert_eq!(verdict.pros_cons.len(), 3);
    assert_eq!(notes.len(), 1, "{notes:?}");
}

#[tokio::test]
async fn test_a_higher_score_from_too_little_is_owned_up_to() {
    let mut comparison = scored();
    comparison.scores[2][0] = Some(10);
    let got = verdict_of(&comparison, json!({"recommendation": ""})).await;
    assert_eq!(
        got.recommendation,
        "Ford Puma scores highest of the options with enough found, with 8.3 out of 10."
    );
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
    };
    odd.scores.push(vec![Some(10), Some(10), Some(10)]);
    odd.scores[1].clear();
    let got = verdict_of(&odd, json!({"recommendation": "Buy the Ford Puma."})).await;
    assert_eq!(got.recommendation, "Buy the Ford Puma.");
}

//! Research runs as the engine reports them, for the tests and the pictures of
//! the progress card. Every name and number is made up.

#![allow(dead_code)] // each file that includes this uses a part of it

use std::time::Instant;

use codemason_app_core::app::research_review_edit::ResearchKind;
use codemason_app_core::research_progress::{ResearchProgress, SessionPhase, StepStatus};
use codemason_research::recipe::compare::{Comparison, Verdict, summary_line};
use codemason_research::recipe::{
    Alternative, Property, RecipeError, RecipeEvent, RecipePlan, StageState, report,
};

/// The stages of a comparison.
pub const COMPARE: [&str; 7] = [
    "Understand",
    "Find alternatives",
    "Your check",
    "Research",
    "Fill gaps",
    "Score",
    "Write",
];

/// The stages of a tracker.
pub const TRACK: [&str; 6] = ["Prepare", "Search", "Items", "Re-check", "Compare", "Write"];

/// The stages of a report.
pub const REPORT: [&str; 5] = ["Plan", "Search", "Analyse", "Write", "Check"];

/// A run of type `kind` that has reported its options and its stages.
pub fn begun(kind: ResearchKind, name: &str, topic: &str) -> ResearchProgress {
    let (type_flag, labels): (_, &[&str]) = match kind {
        ResearchKind::Report => ("", &REPORT),
        ResearchKind::Compare => (" --type compare", &COMPARE),
        ResearchKind::Track => (" --type track", &TRACK),
    };
    let mut run = ResearchProgress::new(name, topic)
        .with_kind(kind)
        .with_invocation(format!("/research create {name} {topic}{type_flag}"));
    run.session_id = Some("s".to_string());
    run.apply(SessionPhase::Setup, StepStatus::Started, "creating");
    let options = "options in use: mode: tiered, output format: academic, tier: full";
    run.apply(SessionPhase::Setup, StepStatus::Done, options);
    let labels = labels.iter().map(ToString::to_string).collect();
    run.apply_recipe(RecipeEvent::Stages { labels });
    run
}

/// Stage `index` is now `state`, with `done` of `total` counted.
pub fn stage(run: &mut ResearchProgress, index: usize, state: StageState, counts: (usize, usize)) {
    run.apply_recipe(RecipeEvent::Stage {
        index,
        state,
        done: counts.0,
        total: counts.1,
        note: String::new(),
    });
}

/// Stage `index` is not needed because of `why`.
pub fn skip(run: &mut ResearchProgress, index: usize, why: &str) {
    run.apply_recipe(RecipeEvent::stage(index, StageState::Skipped, why));
}

/// The run says `text` about its list.
pub fn note(run: &mut ResearchProgress, text: &str) {
    let text = text.to_string();
    run.apply_recipe(RecipeEvent::Note { text });
}

/// The run asks a question in the stage it is in, as the engine reports it.
pub fn ask(run: &mut ResearchProgress, question: &str) {
    let recipe = run.recipe.as_ref().and_then(|recipe| recipe.step());
    let (step, ..) = recipe.expect("a step to ask in");
    let why = format!("clarification needed: {question}");
    run.apply_recipe(RecipeEvent::stage(step - 1, StageState::Failed, why));
    now_doing(run, "", false);
    run.apply_recipe(RecipeEvent::Question);
}

/// The engine's line for a comparison in which each alternative got `scores`
/// for three properties, which count 5, 4 and 1.
pub fn best_line(alternatives: &[(&str, [Option<u8>; 3])]) -> String {
    let property = |(name, weight): (&str, u8)| Property {
        weight,
        ..Property::named(name)
    };
    let option = |(name, _): &(&str, _)| Alternative {
        name: (*name).to_string(),
        sites: 1,
        yours: false,
        named_by: Vec::new(),
    };
    summary_line(&Comparison {
        version: 1,
        topic: "small SUVs".to_string(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: "overall".to_string(),
            alternatives: alternatives.iter().map(option).collect(),
            also_seen: Vec::new(),
            item_kind: "small SUV".to_string(),
            properties: [("Price", 5), ("Boot space", 4), ("Range", 1)]
                .map(property)
                .to_vec(),
        },
        cells: Vec::new(),
        scores: alternatives
            .iter()
            .map(|(_, scores)| scores.to_vec())
            .collect(),
        verdict: Verdict::default(),
        excluded: Vec::new(),
        notes: Vec::new(),
        window: None,
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    })
}

/// [`comparison`], finished: the Puma is the best and the Niro the next.
pub fn finished_comparison() -> ResearchProgress {
    let best = best_line(&[
        ("Ford Puma", [Some(8), Some(8), Some(9)]),
        ("Nissan Juke", [Some(7), Some(6), Some(7)]),
        ("Kia Niro", [Some(8), Some(7), Some(10)]),
        ("Seat Arona", [None; 3]),
        ("MG ZS", [Some(6), Some(7), Some(5)]),
    ]);
    finished(comparison(), &best, Some("RESEARCH-2026-12-24.md"))
}

/// [`report`], finished with `findings` from `sources`.
pub fn finished_report(findings: usize, sources: usize) -> ResearchProgress {
    let mut run = report();
    run.finish(sources, 6, 1, 12);
    run.apply_recipe(RecipeEvent::Result {
        headline: report::summary_line(findings, sources),
        open: Some("RESEARCH-2026-12-24.md".to_string()),
    });
    run
}

/// Go through the stages before `index` and start it.
pub fn reach(run: &mut ResearchProgress, index: usize) {
    reach_from(run, 0, index);
}

/// Go through the stages from `first` to before `index` and start that one.
pub fn reach_from(run: &mut ResearchProgress, first: usize, index: usize) {
    for before in first..index {
        stage(run, before, StageState::Running, (0, 0));
        stage(run, before, StageState::Done, (0, 0));
    }
    stage(run, index, StageState::Running, (0, 0));
}

/// Row `at`, for the alternative `label`: its note, pages and cells filled.
pub fn row(
    run: &mut ResearchProgress,
    at: usize,
    label: &str,
    state: StageState,
    note: &str,
    (pages, done): (usize, usize),
) {
    run.apply_recipe(RecipeEvent::Row {
        id: format!("option-{at}"),
        label: label.to_string(),
        state,
        note: note.to_string(),
        pages,
        done,
        total: 8,
    });
}

/// The run has counted these.
pub fn tallies(run: &mut ResearchProgress, counts: &[(&str, usize)]) {
    for (label, count) in counts {
        run.apply_recipe(RecipeEvent::Tally {
            label: (*label).to_string(),
            count: *count,
        });
    }
}

/// What the run does now, and whether it waits for the model.
pub fn now_doing(run: &mut ResearchProgress, text: &str, waiting: bool) {
    run.apply_recipe(RecipeEvent::Now {
        text: text.to_string(),
        waiting,
    });
}

/// A comparison of five alternatives in its Research stage.
pub fn comparison() -> ResearchProgress {
    use StageState::{Done, Failed, Running, Waiting};
    let topic = "compare the top 5 small SUVs on the market in the UK";
    let mut run = begun(ResearchKind::Compare, "small-suvs-uk", topic);
    reach(&mut run, 3);
    stage(&mut run, 3, Running, (0, 5));
    let names = [
        "Ford Puma",
        "Nissan Juke",
        "Kia Niro",
        "Seat Arona",
        "MG ZS",
    ];
    for (at, name) in names.into_iter().enumerate() {
        row(&mut run, at, name, Waiting, "", (0, 0));
    }
    row(&mut run, 0, names[0], Done, "", (6, 8));
    row(&mut run, 1, names[1], Running, "reading", (4, 5));
    row(&mut run, 2, names[2], Running, "searching", (1, 0));
    row(
        &mut run,
        3,
        names[3],
        Failed,
        "the web could not be searched",
        (0, 0),
    );
    stage(&mut run, 3, Running, (2, 5));
    tallies(
        &mut run,
        &[
            ("pages read", 38),
            ("failed", 2),
            ("not allowed by the site", 3),
            ("site rules not readable", 1),
            ("outside the time span", 0),
            ("cells filled", 13),
            ("conflicts", 1),
        ],
    );
    now_doing(&mut run, "reading cars.example", false);
    run
}

/// A comparison that could read nothing, ended by the engine's error for that.
pub fn without_pages() -> ResearchProgress {
    let mut run = begun(ResearchKind::Compare, "small-suvs-uk", "Puma or Juke");
    reach(&mut run, 3);
    for (at, name) in ["Ford Puma", "Nissan Juke"].into_iter().enumerate() {
        let why = "the web could not be searched";
        row(&mut run, at, name, StageState::Failed, why, (0, 0));
    }
    stage(&mut run, 3, StageState::Running, (2, 2));
    failed(run, &RecipeError::NoPages.to_string())
}

/// A comparison of the twelve alternatives it can hold, with long names.
pub fn twelve() -> ResearchProgress {
    use StageState::{Done, Failed, Running, Waiting};
    let topic = "compare compact family cars with a hybrid engine that can be bought in the UK";
    let mut run = begun(
        ResearchKind::Compare,
        "compact-hybrid-family-cars-uk",
        topic,
    );
    reach(&mut run, 3);
    stage(&mut run, 3, Running, (4, 12));
    for at in 0..12 {
        let name = format!("Example Motors Family Estate {} Hybrid Touring", at + 1);
        let (state, note, counts) = match at {
            0..4 => (Done, "", (12, 8)),
            4 => (Failed, "the web could not be searched", (3, 0)),
            5..8 => (Running, "waiting to be read", (10, 3)),
            _ => (Waiting, "", (0, 0)),
        };
        row(&mut run, at, &name, state, note, counts);
    }
    tallies(&mut run, &[("pages read", 104), ("failed", 11)]);
    now_doing(&mut run, "reading example.com", false);
    run
}

/// A tracker in its Re-check stage.
pub fn tracker() -> ResearchProgress {
    let mut run = begun(ResearchKind::Track, "ai-models", "new AI models");
    reach(&mut run, 3);
    stage(&mut run, 3, StageState::Running, (7, 11));
    let counts = [("pages read", 31), ("items found", 30), ("re-checked", 7)];
    tallies(&mut run, &counts);
    now_doing(&mut run, "reading models.example", false);
    run
}

/// A report that searches.
pub fn report() -> ResearchProgress {
    let mut run = begun(
        ResearchKind::Report,
        "rust-async",
        "async runtimes for Rust",
    );
    reach(&mut run, 1);
    run.apply(SessionPhase::Web, StepStatus::Started, "searching the web");
    for page in 0..24 {
        let page = format!("captured https://docs.example/{page} - Page {page}");
        run.apply(SessionPhase::Web, StepStatus::Done, page);
    }
    let failed = "fetch failed for https://slow.example: timed out";
    run.apply(SessionPhase::Web, StepStatus::Error, failed);
    let closed = "not read https://closed.example: robots.txt";
    for _ in 0..2 {
        run.apply(SessionPhase::Web, StepStatus::Excluded, closed);
    }
    tallies(&mut run, &[("not allowed by the site", 2)]);
    run
}

/// `run`, finished with `headline` and the file `open` as its result.
pub fn finished(mut run: ResearchProgress, headline: &str, open: Option<&str>) -> ResearchProgress {
    now_doing(&mut run, "", false);
    run.finish(38, 2, 0, 3);
    run.apply_recipe(RecipeEvent::Result {
        headline: headline.to_string(),
        open: open.map(ToString::to_string),
    });
    run
}

/// `run`, stopped by the reader.
pub fn stopped(mut run: ResearchProgress) -> ResearchProgress {
    let why = "run cancelled";
    run.apply(SessionPhase::Finalize, StepStatus::Skipped, why);
    run.fail();
    run
}

/// `run`, ended by the error `why`.
pub fn failed(mut run: ResearchProgress, why: &str) -> ResearchProgress {
    let (index, _, _) = run
        .recipe
        .as_ref()
        .and_then(|recipe| recipe.step())
        .expect("a step to fail in");
    run.apply_recipe(RecipeEvent::stage(index - 1, StageState::Failed, why));
    let why = format!("{} failed: {why}", run.name);
    run.apply(SessionPhase::Finalize, StepStatus::Error, why);
    run.fail();
    run
}

/// `run` as it is `secs` after it started, silent for `quiet` seconds, and the
/// time it is then.
pub fn after(mut run: ResearchProgress, secs: u64, quiet: u64) -> (ResearchProgress, Instant) {
    use std::time::Duration;
    let now = run.started_at + Duration::from_secs(secs);
    if let Some(recipe) = run.recipe.as_mut() {
        recipe.last_event = now.checked_sub(Duration::from_secs(quiet)).expect("a time");
    }
    (run, now)
}

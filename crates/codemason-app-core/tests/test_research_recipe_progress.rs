//! Structured progress of a research run in the app: how the engine's
//! `RecipeEvent`s reach a run's tracker, and what the tracker makes of them.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::research_progress::{
    PROGRESS_SENTINEL, RecipeProgress, ResearchProgress, SessionPhase, StepStatus,
    decode_progress_event, encode_cluster_progress_event, encode_progress_event, plain_note,
};
use codemason_research::recipe::compare::{PAGES_READ, PAGES_REFUSED, RULES_UNREADABLE};
use codemason_research::run_config::Depth;
use codemason_research::{
    FetchFailure, FetchFailureKind, InputConfig, NoopAnalysisEngine, RecipeEvent, ResearchKind,
    ResearchManager, ResearchSession, SessionConfig, SessionEvent, SessionObserver, StageState,
    SynthesisEvent, SynthesizeOutcome, WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit,
    WebSearchTool,
};

#[path = "support/mod.rs"]
mod support;

fn stages(labels: &[&str]) -> RecipeEvent {
    RecipeEvent::Stages {
        labels: labels.iter().map(ToString::to_string).collect(),
    }
}

fn row(id: &str, state: StageState, done: usize) -> RecipeEvent {
    RecipeEvent::Row {
        id: id.to_string(),
        label: format!("Option {id}"),
        state,
        note: "reading".to_string(),
        pages: done,
        done,
        total: 8,
    }
}

fn tally(label: &str, count: usize) -> RecipeEvent {
    RecipeEvent::Tally {
        label: label.to_string(),
        count,
    }
}

fn result(open: &str) -> RecipeEvent {
    RecipeEvent::Result {
        headline: "Best: Ford Puma".to_string(),
        open: Some(open.to_string()),
    }
}

/// Progress after `events`.
fn after(events: impl IntoIterator<Item = RecipeEvent>) -> RecipeProgress {
    let now = Instant::now();
    let mut progress = RecipeProgress::new(now);
    for event in events {
        progress.apply(event, now);
    }
    progress
}

fn app_with_run(name: &str) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.begin_research_progress(ResearchProgress::new(name, "topic"));
    app
}

async fn notice(app: &mut App, session: &str, message: String) {
    app.handle_event(Event::AgentNotice {
        session_id: session.to_string(),
        message,
    })
    .await;
}

async fn send(app: &mut App, name: &str, event: RecipeEvent) {
    let message = encode_progress_event(name, "topic", &SessionEvent::Recipe(event));
    notice(app, "s1", message).await;
}

fn tracker<'a>(app: &'a App, name: &str) -> &'a ResearchProgress {
    let mut trackers = app.research_progress.iter();
    trackers.find(|p| p.name == name).expect("a tracker")
}

fn recipe<'a>(app: &'a App, name: &str) -> &'a RecipeProgress {
    tracker(app, name).recipe.as_ref().expect("recipe progress")
}

fn transcript(app: &App) -> Vec<String> {
    let messages = app.session.messages.iter();
    messages.map(|message| message.text_content()).collect()
}

#[test]
fn test_recipe_event_survives_the_notice_round_trip() {
    let events = [
        stages(&["Understand", "Write"]),
        RecipeEvent::Stage {
            index: 1,
            state: StageState::Running,
            done: 2,
            total: 5,
            note: "a \"note\"\nof two lines".to_string(),
        },
        row("option-0", StageState::Failed, 3),
        tally(PAGES_REFUSED, 4),
        RecipeEvent::Now {
            text: "scoring Boot space".to_string(),
            waiting: true,
        },
        RecipeEvent::Note {
            text: "You named 14 alternatives; the first 12 were used.".to_string(),
        },
        RecipeEvent::Question,
        result("RESEARCH-2026-12-24.md"),
        RecipeEvent::Result {
            headline: String::new(),
            open: None,
        },
    ];
    for event in events {
        let message = encode_progress_event("suvs", "topic", &SessionEvent::Recipe(event.clone()));
        let decoded = decode_progress_event(&message).expect("it decodes");
        assert_eq!(decoded.name, "suvs");
        assert_eq!(decoded.topic, "topic");
        assert_eq!(decoded.recipe, Some(event));
    }
}

#[test]
fn test_a_notice_without_recipe_still_decodes() {
    // The payload as it was before it had recipe events.
    let old = format!(
        "{PROGRESS_SENTINEL}{{\"name\":\"n\",\"topic\":\"t\",\"phase\":\"web\",\
         \"status\":\"done\",\"detail\":\"d\",\"total_sources\":null,\"pdf_count\":1,\
         \"youtube_count\":0,\"excluded_count\":0}}"
    );
    let decoded = decode_progress_event(&old).expect("it decodes");
    assert_eq!(decoded.phase, SessionPhase::Web);
    assert_eq!((decoded.detail.as_str(), decoded.pdf_count), ("d", 1));
    assert_eq!((decoded.recipe, decoded.kind), (None, None));
    // And a message with a step is written as it was.
    let step = encode_cluster_progress_event("n", "t", SessionPhase::Web, "done", "d");
    assert!(!step.contains("recipe") && !step.contains("kind"), "{step}");
}

#[test]
fn test_rows_update_in_place() {
    let progress = after([
        row("b", StageState::Waiting, 0),
        row("a", StageState::Waiting, 0),
        row("b", StageState::Done, 8),
    ]);
    let rows: Vec<_> = progress
        .rows
        .iter()
        .map(|row| (row.id.as_str(), row.state, row.done))
        .collect();
    assert_eq!(
        rows,
        [("b", StageState::Done, 8), ("a", StageState::Waiting, 0)]
    );
}

#[test]
fn test_tallies_hold_the_running_total() {
    let progress = after([
        tally(PAGES_READ, 3),
        tally(PAGES_REFUSED, 1),
        tally(PAGES_READ, 5),
        tally(RULES_UNREADABLE, 2),
    ]);
    let expected = [(PAGES_READ, 5), (PAGES_REFUSED, 1), (RULES_UNREADABLE, 2)];
    assert_eq!(
        progress.tallies,
        expected.map(|(label, count)| (label.to_string(), count))
    );
}

#[test]
fn test_a_stage_event_replaces_what_was_known() {
    let counted = RecipeEvent::Stage {
        index: 0,
        state: StageState::Running,
        done: 2,
        total: 5,
        note: "x".to_string(),
    };
    let done = RecipeEvent::stage(0, StageState::Done, "");
    let progress = after([stages(&["One"]), counted, done]);
    let stage = &progress.stages[0];
    assert_eq!(stage.state, StageState::Done);
    assert_eq!((stage.done, stage.total, stage.note.as_str()), (0, 0, ""));
}

#[test]
fn test_a_stage_that_does_not_exist_is_ignored() {
    let unknown = |index| RecipeEvent::stage(index, StageState::Running, "");
    assert_eq!(after([unknown(0)]).stages, []);
    let known = after([stages(&["One"])]);
    let progress = after([stages(&["One"]), unknown(1), unknown(usize::MAX)]);
    assert_eq!(progress.stages, known.stages);
}

#[test]
fn test_step_counts_from_one_and_ends_with_the_run() {
    use StageState::{Done, Failed, Running, Skipped, Waiting};
    let cases: [(&[StageState], Option<(usize, usize, &str)>); 9] = [
        (&[], None),
        (&[Waiting, Waiting, Waiting], Some((1, 3, "One"))),
        (&[Running, Waiting, Waiting], Some((1, 3, "One"))),
        (&[Done, Waiting, Waiting], Some((2, 3, "Two"))),
        (&[Skipped, Skipped, Running], Some((3, 3, "Three"))),
        (&[Skipped, Skipped, Waiting], Some((3, 3, "Three"))),
        (&[Done, Skipped, Done], None),
        (&[Done, Failed, Waiting], None),
        (&[Failed, Waiting, Waiting], None),
    ];
    for (states, expected) in cases {
        let labels = &["One", "Two", "Three"][..states.len()];
        let mut events = vec![stages(labels)];
        let states = states.iter().enumerate();
        events.extend(states.map(|(index, state)| RecipeEvent::stage(index, *state, "")));
        let progress = after(events);
        assert_eq!(progress.step(), expected, "{:?}", progress.stages);
    }
}

#[test]
fn test_quiet_for_starts_at_20_seconds() {
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut progress = RecipeProgress::new(start);
    progress.apply(stages(&["One"]), start);
    let just_before = start + Duration::from_millis(19_999);
    assert_eq!(progress.quiet_for(just_before), None);
    assert_eq!(progress.quiet_for(at(20)), Some(Duration::from_secs(20)));
    assert_eq!(progress.quiet_for(at(34)), Some(Duration::from_secs(34)));

    // Any event starts it again, and the engine's text is kept as it is.
    let now = RecipeEvent::Now {
        text: "scoring Boot space".to_string(),
        waiting: true,
    };
    progress.apply(now, at(34));
    assert_eq!(progress.quiet_for(at(53)), None);
    assert_eq!(progress.quiet_for(at(54)), Some(Duration::from_secs(20)));
    assert_eq!(progress.now, "scoring Boot space");
    assert!(progress.waiting);
    // Measured to a time before the last event.
    assert_eq!(progress.quiet_for(start), None);

    progress.apply(RecipeEvent::stage(0, StageState::Done, ""), at(54));
    assert_eq!(progress.quiet_for(at(500)), None, "the run is over");
}

/// A Report run says little through its stages: its other events count too.
#[test]
fn test_a_step_of_the_log_ends_the_silence() {
    let mut run = ResearchProgress::new("n", "t");
    run.apply_recipe(stages(&["Plan"]));
    let start = run.recipe.as_ref().expect("recipe").last_event;
    let later = start + Duration::from_secs(30);
    let quiet = |run: &ResearchProgress, now| {
        let recipe = run.recipe.as_ref().expect("recipe");
        recipe.quiet_for(now)
    };
    assert_eq!(quiet(&run, later), Some(Duration::from_secs(30)));
    let captured = "captured https://a.example - A";
    run.apply_at(SessionPhase::Web, StepStatus::Done, captured, later);
    assert_eq!(quiet(&run, later), None);
    let end = later + Duration::from_secs(21);
    assert_eq!(quiet(&run, end), Some(Duration::from_secs(21)));
}

/// What a provider answers can be a whole web page, or hold codes for a
/// terminal.
#[test]
fn test_notes_are_one_short_plain_line() {
    let page = format!(
        "\u{1b}[31mthe model failed\u{1b}[0m:\n<!DOCTYPE html><html><head>\
         <title>502 Bad\u{202e} Gateway</title></head><body class=\"x\">{}</body></html>",
        "sorry ".repeat(400)
    );
    let failed = |note: &str| {
        let RecipeEvent::Row {
            id,
            label,
            pages,
            done,
            total,
            ..
        } = row("a", StageState::Failed, 0)
        else {
            unreachable!("a row")
        };
        RecipeEvent::Row {
            id,
            label,
            state: StageState::Failed,
            note: note.to_string(),
            pages,
            done,
            total,
        }
    };
    let progress = after([
        stages(&["One"]),
        RecipeEvent::stage(0, StageState::Failed, page.clone()),
        failed(&page),
    ]);
    for note in [&progress.stages[0].note, &progress.rows[0].note] {
        assert!(
            note.starts_with("the model failed: 502 Bad Gateway sorry sorry"),
            "{note}"
        );
        assert!(note.ends_with("..."), "{note}");
        assert!(note.chars().count() <= 200, "{}", note.chars().count());
        assert!(!note.contains(['<', '\n', '\u{1b}', '\u{202e}']), "{note}");
    }
    // What only looks like a tag stays.
    let progress = after([failed("fewer than 3 < 5 pages, 7 > 5")]);
    assert_eq!(progress.rows[0].note, "fewer than 3 < 5 pages, 7 > 5");
    // The names and the line under them come from pages and models too.
    let progress = after([
        RecipeEvent::Now {
            text: "reading \u{1b}[1ma.example\n".to_string(),
            waiting: false,
        },
        RecipeEvent::Result {
            headline: "Best:\u{7} Ford Puma".to_string(),
            open: None,
        },
    ]);
    assert_eq!(progress.now, "reading a.example");
    assert_eq!(progress.headline.as_deref(), Some("Best: Ford Puma"));
}

/// Only the engine's word opens a question: a stage also ends as failed when the
/// run is stopped or fails, and the run is then alive for a while yet.
#[test]
fn test_a_run_with_an_open_question_waits_for_an_answer() {
    let mut run = ResearchProgress::new("n", "t");
    assert!(!run.waits_for_answer());
    run.apply_recipe(stages(&["Plan", "Write"]));
    assert!(!run.waits_for_answer());
    run.apply_recipe(RecipeEvent::stage(0, StageState::Failed, "a question"));
    assert!(
        !run.waits_for_answer(),
        "it was stopped, for all that is known"
    );
    run.apply_recipe(RecipeEvent::Question);
    assert!(run.waits_for_answer());
    // The answer starts the stages over.
    let mut answered = run.clone();
    answered.apply_recipe(stages(&["Plan", "Write"]));
    assert!(!answered.waits_for_answer());
    run.fail();
    assert!(!run.waits_for_answer(), "the run is over");
}

/// What the run does not do as asked is told once, whole, until it starts over.
#[test]
fn test_notes_of_the_run_are_kept_as_plain_sentences() {
    let note = |text: &str| RecipeEvent::Note {
        text: text.to_string(),
    };
    let names: Vec<String> = (13..=24).map(|n| format!("Example Estate {n}")).collect();
    let cut = format!(
        "A comparison holds 12 alternatives, so these were left out: {}.",
        names.join(", ")
    );
    assert!(cut.len() > 200, "{}", cut.len());
    let mut progress = after([
        stages(&["One"]),
        note(&cut),
        note("the \u{1b}[31mfirst\u{202e} 12\nwere <b>used</b>"),
        note(&cut),
        note(" "),
        note(&"x".repeat(5000)),
    ]);
    assert_eq!(progress.notes.len(), 3, "{:?}", progress.notes);
    assert_eq!(progress.notes[0], cut);
    assert_eq!(progress.notes[1], "the first 12 were used");
    assert!(progress.notes[2].chars().count() <= 600);
    progress.apply(stages(&["One"]), Instant::now());
    assert_eq!(progress.notes, [""; 0]);
}

/// The engine writes names for the cells of a table.
#[test]
fn test_names_have_no_escapes_on_the_card() {
    let name = "Example \\| Estate";
    let note = RecipeEvent::Note {
        text: format!("{name} was left out."),
    };
    let row = RecipeEvent::Row {
        id: "option-0".to_string(),
        label: name.to_string(),
        state: StageState::Running,
        note: String::new(),
        pages: 0,
        done: 0,
        total: 0,
    };
    let now = RecipeEvent::Now {
        text: format!("reading about {name}"),
        waiting: false,
    };
    let done = RecipeEvent::Result {
        headline: format!("Best: {name}, 8.1 of 10"),
        open: None,
    };
    let progress = after([stages(&["One"]), note, row, now, done]);
    assert_eq!(progress.rows[0].label, "Example | Estate");
    assert_eq!(progress.notes, ["Example | Estate was left out."]);
    assert_eq!(progress.now, "reading about Example | Estate");
    let best = "Best: Example | Estate, 8.1 of 10";
    assert_eq!(progress.headline.as_deref(), Some(best));
}

/// Characters that turn a text round or carry a hidden one.
#[test]
fn test_a_note_hides_nothing() {
    let hidden = "a\u{61c}b\u{e0001}\u{e0041}\u{e007f}c";
    assert_eq!(plain_note(hidden), "abc");
}

/// An error can be as large as a page, and is no page.
#[test]
fn test_a_large_error_is_cleaned_at_once() {
    let text = format!("{}>", "<".repeat(1_000_000));
    let begun = Instant::now();
    assert!(plain_note(&text).starts_with("<<<"));
    assert!(plain_note(&"<a".repeat(500_000)).starts_with("<a<a"));
    assert!(begun.elapsed() < Duration::from_secs(5));
}

/// The error of a failed run is made plain once, when the run ends.
#[test]
fn test_a_failed_run_has_its_error_in_plain_words() {
    let mut run = ResearchProgress::new("suvs", "small SUVs");
    let error = "suvs failed: <b>503</b> the server\u{202e} is busy";
    run.apply(SessionPhase::Finalize, StepStatus::Error, error);
    run.fail();
    assert_eq!(run.failure.as_deref(), Some("503 the server is busy"));
    let mut stopped = ResearchProgress::new("suvs", "small SUVs");
    stopped.apply(SessionPhase::Finalize, StepStatus::Skipped, "cancelled");
    stopped.fail();
    assert_eq!(stopped.failure, None);
}

/// The log keeps the lines of a detail and nothing that hides in them.
#[test]
fn test_the_log_line_of_a_pipeline_step_is_clean() {
    let message = encode_progress_event(
        "suvs",
        "topic",
        &SessionEvent::RunStep {
            step: "what to \u{202e}watch".to_string(),
            status: "not used".to_string(),
            detail: Some("\u{1b}[31mred\u{7}\u{200b}\n| a | b |".to_string()),
        },
    );
    let decoded = decode_progress_event(&message).expect("it decodes");
    assert_eq!(
        decoded.detail,
        "pipeline step: what to watch (red\n| a | b |)"
    );
}

/// Text of a model, a provider or a page is as clean in the log as the rest.
#[test]
fn test_no_text_in_the_log_hides_anything() {
    let bad = "\u{1b}[31mone\u{202e}\u{61c}\u{e0041}\u{7} two\nthree\tfour".to_string();
    let good = "one two\nthree four";
    let cases = [
        (
            SessionEvent::QueriesDecomposed {
                queries: vec![bad.clone()],
            },
            format!("decomposed into 1 query:\n  - {good}"),
        ),
        (
            SessionEvent::ResearcherCompleted {
                id: "r1".to_string(),
                summary: bad.clone(),
            },
            format!("researcher r1 completed: {good}"),
        ),
        (
            SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult {
                outcome: SynthesizeOutcome::FallbackError,
                detail: Some(bad.clone()),
            }),
            format!("LLM synthesis failed: {good} - using mechanical fallback"),
        ),
        (
            SessionEvent::WebSearchFailed { error: bad },
            format!("web search failed: {good}"),
        ),
    ];
    let (events, expected): (Vec<_>, Vec<_>) = cases.into_iter().unzip();
    let shown: Vec<_> = events
        .iter()
        .map(|event| {
            let message = encode_progress_event("suvs", "topic", event);
            decode_progress_event(&message).expect("it decodes").detail
        })
        .collect();
    assert_eq!(shown, expected);
}

/// The limit of the web search says something while the search runs, and not
/// before or after.
#[test]
fn test_the_limit_of_the_web_search_goes_with_the_search() {
    let mut run = ResearchProgress::new("n", "t");
    run.apply_recipe(stages(&["Plan", "Search", "Analyse"]));
    run.apply_recipe(RecipeEvent::stage(0, StageState::Running, ""));
    let start = "pipeline step: web_phase_start (web phase deadline: 300s)";
    run.apply(SessionPhase::Web, StepStatus::Started, start);
    assert_eq!(run.web_search_ends(), None, "it plans");
    run.apply_recipe(RecipeEvent::stage(0, StageState::Done, ""));
    run.apply_recipe(RecipeEvent::stage(1, StageState::Running, ""));
    assert!(
        run.web_search_ends()
            .is_some_and(|end| end > Instant::now())
    );
    run.apply_recipe(RecipeEvent::stage(1, StageState::Done, ""));
    run.apply_recipe(RecipeEvent::stage(2, StageState::Running, ""));
    assert_eq!(run.web_search_ends(), None, "it analyses");
    assert_eq!((run.web_phase_deadline, run.web_phase_secs), (None, None));
}

#[test]
fn test_the_depth_comes_from_the_options_in_use() {
    let depth_of = |detail: &str| {
        let mut run = ResearchProgress::new("n", "t");
        run.apply(SessionPhase::Setup, StepStatus::Done, detail);
        run.depth()
    };
    let deep = "options in use: mode: tiered, tier: full, depth: deep, iterations: 2";
    assert_eq!(depth_of(deep), Some(Depth::Deep));
    // A run without a depth is a standard one.
    let none = "options in use: mode: tiered, from-url: https://a.example/depth: x";
    assert_eq!(depth_of(none), Some(Depth::Standard));
    assert_eq!(depth_of("ready"), None, "not known yet");
}

/// Retry runs what the Create screen sent, quotes and backslashes included.
#[tokio::test]
async fn test_retry_repeats_the_command_of_the_create_screen() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    let topic = r#"the "best" C:\tools \ and "\" --type"#;
    let mut create = codemason_app_core::app::research_menu::ResearchCreate::default();
    create.name = "tools".to_string();
    create.topic = topic.to_string();
    create.kind = ResearchKind::Compare;
    let mut events = app.event_bus.subscribe();
    app.research_create_from_menu(&create);
    for _ in 0..2 {
        let card = tracker(&app, "tools");
        assert_eq!(
            (card.topic.as_str(), card.kind),
            (topic, ResearchKind::Compare)
        );
        assert_eq!(card.invocation, Some(create.invocation()));
        let line = create.invocation();
        while tracker(&app, "tools").is_running() {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv());
            app.handle_event(event.await.expect("in time").expect("an event"))
                .await;
        }
        app.research_run_from_card("tools", topic, &line);
    }
}

/// Also when the topic or a value looks like a flag.
#[tokio::test]
async fn test_retry_repeats_values_that_look_like_flags() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    let topic = "--use-local or not";
    let mut create = codemason_app_core::app::research_menu::ResearchCreate::default();
    create.name = "flags".to_string();
    create.topic = topic.to_string();
    create.kind = ResearchKind::Compare;
    let mut events = app.event_bus.subscribe();
    app.research_create_from_menu(&create);
    while tracker(&app, "flags").is_running() {
        let event = tokio::time::timeout(Duration::from_secs(60), events.recv());
        app.handle_event(event.await.expect("in time").expect("an event"))
            .await;
    }
    // Under a name of its own, so that the folder of the first is not in the way.
    let line = create
        .invocation()
        .replacen("create flags", "create again", 1);
    app.research_run_from_card("again", topic, &line);
    let card = tracker(&app, "again");
    assert!(card.is_running(), "{:?}", card.steps);
    assert_eq!(card.topic, topic);
}

/// A line that was typed means the same when it is run again.
#[tokio::test]
async fn test_retry_repeats_a_typed_command() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command(r#"/research create paths "C:\tools\" and \\srv --type compare"#)
        .await;
    let first = tracker(&app, "paths").clone();
    assert_eq!(first.topic, r"C:\tools\ and \\srv");
    while tracker(&app, "paths").is_running() {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv());
        app.handle_event(event.await.expect("in time").expect("an event"))
            .await;
    }
    let line = first.invocation.expect("a command");
    app.research_run_from_card("paths", &first.topic, &line);
    let again = tracker(&app, "paths");
    assert!(again.is_running());
    assert_eq!((&again.topic, again.kind), (&first.topic, first.kind));
}

#[test]
fn test_open_is_a_plain_file_name() {
    let good = after([result("UPDATE-2026-12-24-2.md")]);
    assert_eq!(good.open.as_deref(), Some("UPDATE-2026-12-24-2.md"));
    assert_eq!(good.headline.as_deref(), Some("Best: Ford Puma"));
    let bad = [
        "",
        ".",
        "..",
        "../plan.json",
        "/etc/passwd",
        "a/b.md",
        "a\\b.md",
        "C:x.md",
    ];
    for file in bad {
        let progress = after([result(file)]);
        assert_eq!(progress.open, None, "{file:?}");
        assert!(progress.headline.is_some(), "the headline is kept");
    }
}

/// A run that asked a question first runs again from its first stage.
#[test]
fn test_new_stages_start_over() {
    let progress = after([
        stages(&["One"]),
        tally(PAGES_READ, 3),
        row("a", StageState::Running, 1),
        stages(&["One", "Two"]),
    ]);
    assert_eq!(progress, {
        let mut fresh = after([stages(&["One", "Two"])]);
        fresh.last_event = progress.last_event;
        fresh
    });
}

#[tokio::test]
async fn test_recipe_events_write_no_line() {
    let mut app = app_with_run("suvs");
    let before = (transcript(&app), app.log_entries.len(), app.status.clone());
    let events = [
        stages(&["Understand", "Write"]),
        RecipeEvent::stage(0, StageState::Running, "a note"),
        row("option-0", StageState::Running, 3),
        tally(PAGES_REFUSED, 2),
        tally(RULES_UNREADABLE, 1),
        RecipeEvent::Now {
            text: "reading a.example".to_string(),
            waiting: false,
        },
    ];
    for event in events {
        send(&mut app, "suvs", event).await;
    }
    let recipe = recipe(&app, "suvs");
    assert_eq!(recipe.step(), Some((1, 2, "Understand")));
    assert_eq!(recipe.rows.len(), 1);
    assert_eq!(recipe.now, "reading a.example");
    let refused = [(PAGES_REFUSED, 2), (RULES_UNREADABLE, 1)];
    assert_eq!(
        recipe.tallies,
        refused.map(|(label, count)| (label.to_string(), count))
    );
    assert_eq!(tracker(&app, "suvs").steps.len(), 0);
    let after = (transcript(&app), app.log_entries.len(), app.status.clone());
    assert_eq!(after, before);
}

#[tokio::test]
async fn test_an_undecodable_notice_gives_no_bubble() {
    let mut app = app_with_run("suvs");
    let before = transcript(&app);
    let good = encode_progress_event(
        "suvs",
        "topic",
        &SessionEvent::Recipe(RecipeEvent::stage(0, StageState::Running, "")),
    );
    let from_a_newer_engine = good.replace("\"event\":\"stage\"", "\"event\":\"chart\"");
    assert_ne!(from_a_newer_engine, good);
    let cut = good[..good.len() - 5].to_string();
    for message in [from_a_newer_engine, cut, format!("{PROGRESS_SENTINEL}{{}}")] {
        assert!(decode_progress_event(&message).is_none());
        notice(&mut app, "s1", message).await;
    }
    assert_eq!(transcript(&app), before);
    assert!(tracker(&app, "suvs").recipe.is_none());
}

/// An event of a run whose tracker is gone must not start a card that never
/// ends.
#[tokio::test]
async fn test_only_new_stages_open_a_card() {
    let mut app = app_with_run("other");
    send(&mut app, "suvs", result("RESEARCH-2026-12-24.md")).await;
    assert_eq!(app.research_progress.len(), 1);
    send(&mut app, "suvs", stages(&["One"])).await;
    assert_eq!(recipe(&app, "suvs").step(), Some((1, 1, "One")));
}

#[tokio::test]
async fn test_an_ended_run_has_nothing_open() {
    for (status, stage) in [
        ("error", StageState::Failed),
        ("skipped", StageState::Failed),
    ] {
        let mut app = app_with_run("suvs");
        send(&mut app, "suvs", stages(&["One", "Two"])).await;
        send(
            &mut app,
            "suvs",
            RecipeEvent::stage(0, StageState::Running, ""),
        )
        .await;
        send(&mut app, "suvs", row("a", StageState::Running, 1)).await;
        let now = RecipeEvent::Now {
            text: "x".to_string(),
            waiting: true,
        };
        send(&mut app, "suvs", now).await;
        let end =
            encode_cluster_progress_event("suvs", "suvs", SessionPhase::Finalize, status, "over");
        notice(&mut app, "s1", end).await;
        assert!(!tracker(&app, "suvs").is_running());
        let recipe = recipe(&app, "suvs");
        assert_eq!(recipe.step(), None, "{status}");
        assert_eq!(recipe.stages[0].state, stage);
        assert_eq!(recipe.stages[1].state, StageState::Waiting);
        assert_eq!(recipe.rows[0].state, StageState::Failed);
        assert_eq!((recipe.now.as_str(), recipe.waiting), ("", false));
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(recipe.quiet_for(later), None);
    }
}

/// The result arrives after the event that ends the run.
#[tokio::test]
async fn test_a_finished_run_gets_its_result() {
    let mut app = app_with_run("suvs");
    send(&mut app, "suvs", stages(&["One"])).await;
    send(
        &mut app,
        "suvs",
        RecipeEvent::stage(0, StageState::Running, ""),
    )
    .await;
    let done = SessionEvent::Done {
        total_sources: 3,
        pdf_count: 0,
        youtube_count: 0,
        excluded_count: 0,
    };
    notice(
        &mut app,
        "s1",
        encode_progress_event("suvs", "topic", &done),
    )
    .await;
    assert_eq!(recipe(&app, "suvs").step(), None);
    send(&mut app, "suvs", result("RESEARCH-2026-12-24.md")).await;
    let run = tracker(&app, "suvs");
    assert!(!run.is_running());
    let open = run.recipe.as_ref().and_then(|r| r.open.as_deref());
    assert_eq!(open, Some("RESEARCH-2026-12-24.md"));
}

/// A run goes on after its session was closed; its card must not stay alive.
#[tokio::test]
async fn test_the_card_of_a_closed_session_still_ends() {
    let mut app = app_with_run("suvs");
    send(&mut app, "suvs", stages(&["One"])).await;
    app.session.session_id = Some("s2".to_string());
    let before = transcript(&app);
    let end = encode_cluster_progress_event("suvs", "suvs", SessionPhase::Finalize, "error", "no");
    notice(&mut app, "s1", end.clone()).await;
    assert!(!tracker(&app, "suvs").is_running());
    // Nothing of it is shown in the session in front, and no card is made up.
    notice(&mut app, "s3", end).await;
    assert_eq!(app.research_progress.len(), 1);
    assert_eq!(transcript(&app), before);
}

// -- The type -------------------------------------------------------------

/// An app in a folder of its own, with no model: every recipe run fails before
/// it searches.
fn app_in(dir: &std::path::Path) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.agent_info.model = None;
    app.cwd_path = dir.to_path_buf();
    app
}

#[tokio::test]
async fn test_the_type_comes_from_the_request() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    let kind_of = |app: &App, name: &str| tracker(app, name).kind;

    app.execute_slash_command("/research create suvs small cars --type compare")
        .await;
    assert_eq!(kind_of(&app, "suvs"), ResearchKind::Compare);
    app.execute_slash_command("/research update report --type track")
        .await;
    assert_eq!(kind_of(&app, "report"), ResearchKind::Track);
}

#[tokio::test]
async fn test_an_update_learns_its_type_from_the_item() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_in(dir.path());
    let item = dir.path().join("research/models");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: models\ntitle: \"AI models\"\ntopic: \"ai models\"\ntype: track\n\
         status: complete\ncreated: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models --type track\"\n---\n\n# AI models\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research update models").await;
    while tracker(&app, "models").is_running() {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv());
        app.handle_event(event.await.expect("in time").expect("an event"))
            .await;
    }
    let run = tracker(&app, "models");
    assert_eq!(run.kind, ResearchKind::Track, "{:?}", run.steps);
}

// -- A real run -----------------------------------------------------------

/// Every search finds the same two pages, and neither may be read.
struct ClosedSites;

#[async_trait::async_trait]
impl WebSearchTool for ClosedSites {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let hit = |url: &str| WebSearchHit {
            url: url.to_string(),
            title: format!("{query} widgets guide"),
            snippet: format!("{query}: widgets"),
            matched_query: query.to_string(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        };
        Ok(vec![
            hit("https://closed.example/widgets"),
            hit("https://broken.example/widgets"),
        ])
    }
}

#[async_trait::async_trait]
impl WebFetchTool for ClosedSites {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        Err(refusal(url))
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        Err(refusal(url))
    }
}

/// What the page reader says of a page its site keeps from it.
fn refusal(url: &str) -> anyhow::Error {
    let kind = if url.contains("closed") {
        FetchFailureKind::SiteRules
    } else {
        FetchFailureKind::SiteRulesUnreadable
    };
    FetchFailure::new(kind, "robots.txt").into()
}

/// Publishes to the app as the app's own observer does.
#[derive(Default)]
struct Notices(Mutex<Vec<String>>);

impl SessionObserver for Notices {
    fn on_event(&self, event: SessionEvent) {
        let message = encode_progress_event("widgets", "widgets", &event);
        self.0.lock().expect("notices").push(message);
    }
}

/// A Report run counts the pages its sites did not allow, as a comparison and a
/// tracker do, and the app keeps the counts.
#[tokio::test]
async fn test_a_report_run_counts_refused_pages_on_its_card() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let web = WebGatherer::new(Arc::new(ClosedSites), Arc::new(ClosedSites));
    let session = ResearchSession::new(
        ResearchManager::new(dir.path()),
        Some(web),
        None,
        Arc::new(NoopAnalysisEngine),
    );
    let config = SessionConfig {
        input: InputConfig {
            topic: "widgets".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let notices = Arc::new(Notices::default());
    let outcome = session
        .run("widgets", "Widgets", &config, notices.clone())
        .await;
    let mut app = app_with_run("widgets");
    let messages = std::mem::take(&mut *notices.0.lock().expect("notices"));
    for message in messages {
        notice(&mut app, "s1", message).await;
    }
    let recipe = recipe(&app, "widgets");
    let refused = [(PAGES_REFUSED, 1), (RULES_UNREADABLE, 1)];
    for (label, count) in refused {
        assert!(
            recipe.tallies.contains(&(label.to_string(), count)),
            "{label}: {:?} {:?}",
            recipe.tallies,
            outcome.as_ref().map(|o| o.sources.len())
        );
    }
}

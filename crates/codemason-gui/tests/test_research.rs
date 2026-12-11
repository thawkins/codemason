//! Tests for the research run card as the window draws it: a run's progress
//! message is recognised by the transcript and drawn as
//! [`codemason_gui::panels::research_widget`]'s card, from app-core's live
//! tracker, in the transcript of the session that started it.
//!
//! Each test delivers progress notices through app-core's event handler, as the
//! research crate publishes them, so the message and the tracker are the ones a
//! real run produces. Nothing sleeps or writes to disk.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::deck_progress::{
    DECK_PROGRESS_SENTINEL, DeckTracker, decode_deck_progress_event,
};
use codemason_app_core::research_progress::{
    ResearchProgress, SessionPhase, StepStatus, encode_cluster_progress_event,
};
use codemason_gui::Shell;
use codemason_gui::panels::research_widget::{
    COMPLETE_WORD, FAILED_WORD, PHASES_LABEL, TOOL_LABEL,
};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A harness over a shell whose App `configure` prepared, after one run.
fn harness(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    configure(&mut app);
    // The core draws glyphs (status icons, box drawing) that egui's bundled
    // fonts lack; the harness does not install the window's fonts.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 800.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), Shell::new(app));
    harness.run();
    (runtime, harness)
}

/// Deliver one progress notice for run `name` through app-core's event
/// handler, then draw.
fn notice(
    runtime: &tokio::runtime::Runtime,
    harness: &mut Harness<'static, Shell>,
    name: &str,
    phase: SessionPhase,
    status: &str,
    detail: &str,
) {
    let message = encode_cluster_progress_event(name, name, phase, status, detail);
    let app = harness.state_mut().app_mut();
    // Notices are routed to the session they name, as in the TUI tests.
    let session_id = app
        .session
        .session_id
        .get_or_insert_with(|| "s1".to_string())
        .clone();
    runtime.block_on(app.handle_event(Event::AgentNotice {
        session_id,
        message,
    }));
    harness.run();
}

/// Apply one deck stage report to `tracker`, encoded as the research crate
/// publishes it.
fn deck_report(tracker: &mut DeckTracker, stage: &str, status: &str, detail: &str) {
    let message = format!(
        "{DECK_PROGRESS_SENTINEL}{}",
        serde_json::json!({
            "name": "q3-review",
            "stage": stage,
            "status": status,
            "detail": detail,
            "completed": 2,
            "total": 5,
        })
    );
    let decoded = decode_deck_progress_event(&message).expect("deck report decodes");
    tracker.apply(&decoded.event());
}

/// The text of the drawn node labelled `text`, from its `value` or `label`.
fn node_text(harness: &Harness<'_, Shell>, text: &str) -> String {
    let node = harness.get_by_label(text).accesskit_node();
    node.value().or_else(|| node.label()).unwrap_or_default()
}

/// Mark run `name` stopped, as a run's last report does, then draw again.
///
/// A stopped card shows its outcome (badge, final rail and counts) where a
/// running card shows its live progress (R-30).
fn stop_run(harness: &mut Harness<'static, Shell>, name: &str) {
    let progress = harness
        .state_mut()
        .app_mut()
        .research_progress
        .iter_mut()
        .find(|p| p.name == name)
        .expect("the run's tracker");
    // A run's last report completes the phase it was in, then the run stops.
    if let Some(step) = progress.steps.last_mut()
        && step.status == StepStatus::Started
    {
        step.status = StepStatus::Done;
    }
    progress.done = true;
    harness.run();
}

#[test]
fn test_research_run_draws_its_card_in_the_transcript() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Setup,
        "done",
        "workspace ready",
    );
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "started",
        "searching 12 queries",
    );
    // The card names the run, and its topic sits under it.
    assert!(
        harness
            .query_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} rust-async"))
            .is_some()
    );
    // The card names the run, and its topic sits under it. The notice helper
    // passes the run's name as its topic, so the topic line repeats the name.
    assert_eq!(harness.query_all_by_label("rust-async").count(), 1);
    // R-30: while the run is under way the card already shows its phase rail
    // and its activity line, so a reader sees where it is. (Before R-30 a
    // running card carried neither; the plan changed that.)
    assert!(
        harness.query_by_label_contains(PHASES_LABEL).is_some(),
        "a running card carries its rail"
    );
    assert!(
        harness
            .query_by_label_contains("searching 12 queries")
            .is_some()
    );

    stop_run(&mut harness, "rust-async");
    // The rail says which phase the run finished in, of the phases it reported.
    assert!(
        harness
            .query_by_role_and_label(Role::ProgressIndicator, "Research phases: 2 of 2 done")
            .is_some()
    );
    // The activity line is the last step's detail, and nothing else: the phase
    // is on the rail, so it is not repeated in front of the sentence.
    assert_eq!(
        node_text(&harness, "searching 12 queries"),
        "searching 12 queries"
    );
}

#[test]
fn test_research_card_states_counts_and_leaves_zeros_out() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "started",
        "searching",
    );
    // Per-URL captures and failures are counts, not log lines.
    for url in ["https://a", "https://b"] {
        notice(
            &rt,
            &mut harness,
            "rust-async",
            SessionPhase::Web,
            "captured",
            &format!("captured {url}"),
        );
    }
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "error",
        "fetch failed for https://c",
    );
    stop_run(&mut harness, "rust-async");
    assert!(harness.query_by_label("2 fetched").is_some());
    assert!(harness.query_by_label("1 failed").is_some());
    // Nothing was excluded, so the card does not say so.
    assert!(harness.query_by_label_contains("excluded").is_none());
    // The two capture events and the failure added no rows: one step, the
    // web phase's.
    assert!(harness.query_by_label("1 step").is_some());
}

#[test]
fn test_research_card_groups_steps_into_one_row_per_phase() {
    let (rt, mut harness) = harness(|_app| {});
    for (phase, status, detail) in [
        (SessionPhase::Setup, "done", "workspace ready"),
        (SessionPhase::Web, "started", "searching"),
        (SessionPhase::Web, "done", "3 source(s) captured"),
        (SessionPhase::Local, "started", "scanning files"),
        (SessionPhase::Local, "done", "2 file(s) captured"),
        (SessionPhase::Synthesize, "started", "synthesizing"),
    ] {
        notice(&rt, &mut harness, "rust-async", phase, status, detail);
    }
    // Six reports over four phases: the rail is four nodes long, not six.
    stop_run(&mut harness, "rust-async");
    assert!(
        harness
            .query_by_role_and_label(Role::ProgressIndicator, "Research phases: 4 of 4 done")
            .is_some()
    );
    // Every report is still there, one click away, and the summary does not
    // repeat them. Four steps over four phases: setup, web, local, synthesis.
    assert!(harness.query_by_label("4 steps").is_some());
    assert!(
        harness
            .query_by_label_contains("source(s) captured")
            .is_none()
    );
}

#[test]
fn test_research_card_opens_its_log_when_the_disclosure_is_clicked() {
    let (rt, mut harness) = harness(|_app| {});
    for (phase, status, detail) in [
        (SessionPhase::Setup, "done", "workspace ready"),
        (SessionPhase::Web, "started", "searching the web"),
    ] {
        notice(&rt, &mut harness, "rust-async", phase, status, detail);
    }
    // Collapsed: the setup step's detail is not on screen.
    assert!(harness.query_by_label_contains("workspace ready").is_none());
    harness
        .get_by_role_and_label(Role::ListItem, "2 steps")
        .click();
    harness.run();
    // Opened: the log the card stands in for, complete - the step's own status
    // icon, phase and detail, exactly as the message holds them. A condensed
    // summary would drop the icon, leaving no way to tell a finished step from a
    // failed or skipped one.
    let setup = node_text(&harness, "  [ok] setup    - workspace ready");
    assert_eq!(setup, "  [ok] setup    - workspace ready");
}

#[test]
fn test_research_card_is_not_drawn_over_another_sessions_run_of_the_same_name() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "started",
        "searching",
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} rust-async"))
            .is_some()
    );
    // Another session starts a run under the same name. app-core keeps one
    // tracker per name, and it belongs to that session now: this transcript's
    // message must fall back to the log it holds rather than describe a run that
    // is not its own.
    let app = harness.state_mut().app_mut();
    for progress in &mut app.research_progress {
        progress.session_id = Some("another-session".to_string());
    }
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} rust-async"))
            .is_none()
    );
    // The message itself is still there, drawn as the log it holds.
    assert!(
        harness
            .query_by_label_contains("Research Progress")
            .is_some()
    );
}

#[test]
fn test_research_card_reports_a_finished_run_and_keeps_its_counts() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "started",
        "searching",
    );
    // app-core finishes the tracker when the run's final count arrives.
    for progress in &mut harness.state_mut().app_mut().research_progress {
        progress.finish(4, 1, 0, 2);
    }
    harness.run();
    harness.get_by_label(COMPLETE_WORD);
    assert!(harness.query_by_label("4 sources").is_some());
    assert!(harness.query_by_label("1 PDF").is_some());
    // The two excluded sources of the final count are not the live figure.
    assert!(harness.query_by_label_contains("excluded").is_none());
}

#[test]
fn test_research_card_reports_a_failed_run_with_its_reason() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Web,
        "started",
        "searching",
    );
    notice(
        &rt,
        &mut harness,
        "rust-async",
        SessionPhase::Finalize,
        "error",
        "rust-async failed: provider unreachable",
    );
    harness.get_by_label(FAILED_WORD);
    // The failure is one sentence in the card, where the run is: since R-31 it
    // is the card's error banner rather than its activity line.
    assert_eq!(
        harness
            .query_all_by_role_and_label(Role::Alert, "rust-async failed: provider unreachable")
            .count(),
        1
    );
    // The card says how it ended once; the word is not also a step row.
    assert!(harness.query_by_label(FAILED_WORD).is_some());
}

#[test]
fn test_deck_run_draws_its_stage_rail_and_reason() {
    let (rt, mut harness) = harness(|app| {
        app.session.session_id = Some("s1".to_string());
        let mut progress = ResearchProgress::new("q3-review", "q3-review");
        // The tracker belongs to the session whose transcript shows the message.
        progress.session_id = Some("s1".to_string());
        let mut deck = DeckTracker::new();
        deck_report(&mut deck, "select", "done", "3 items");
        deck_report(&mut deck, "read", "started", "reading sources");
        progress.deck = Some(deck);
        app.research_progress.push(progress);
    });
    // The message is what puts the card in the transcript.
    notice(
        &rt,
        &mut harness,
        "q3-review",
        SessionPhase::Finalize,
        "error",
        "research item `q3-review` not found",
    );
    // The rail is drawn, and no stage is left marked current: the run stopped,
    // so the stage it stopped in is not still going.
    assert!(
        harness
            .query_by_role_and_label(Role::ProgressIndicator, "Deck stages: 1 of 2 done")
            .is_some(),
        "the deck rail is drawn"
    );
    // The failure reason is stated in the card.
    assert!(harness.query_by_label(FAILED_WORD).is_some());
    // Since R-31 the reason is the card's error banner, without the
    // `Failed:` prefix the badge already says.
    assert!(
        harness
            .query_by_role_and_label(Role::Alert, "research item `q3-review` not found")
            .is_some(),
        "the deck's failure is stated in the card"
    );
    // The stage counter of a countable stage is in the log, one click away.
    harness
        .get_by_role_and_label(Role::ListItem, "2 stages")
        .click();
    harness.run();
    assert_eq!(harness.query_all_by_label_contains("[2/5]").count(), 2);
}

#[test]
fn test_two_runs_draw_two_cards() {
    let (rt, mut harness) = harness(|_app| {});
    notice(
        &rt,
        &mut harness,
        "first",
        SessionPhase::Web,
        "started",
        "searching first",
    );
    notice(
        &rt,
        &mut harness,
        "second",
        SessionPhase::Web,
        "started",
        "searching second",
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} first"))
            .is_some()
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} second"))
            .is_some()
    );
    // R-30: both runs are under way and each card already carries its own
    // rail. (Before R-30 neither did.)
    assert_eq!(harness.query_all_by_label_contains(PHASES_LABEL).count(), 2);
    // Once both have stopped, each card carries its own rail.
    stop_run(&mut harness, "first");
    stop_run(&mut harness, "second");
    assert_eq!(
        harness
            .query_all_by_label("Research phases: 1 of 1 done")
            .count(),
        2
    );
}

#[test]
fn test_progress_notice_is_a_research_block_not_markdown() {
    // The recognition itself: the message the renderer writes is the block the
    // card stands in for, and a reply that merely opens the same way is not.
    let name = codemason_app_core::message_blocks::split_research_progress(
        "[research] Research Progress - `rust-async`\nTopic: async rust\n",
    );
    assert_eq!(name, Some("rust-async"));
    assert_eq!(
        codemason_app_core::message_blocks::split_research_progress("Research Progress - x"),
        None
    );
    assert_eq!(
        codemason_app_core::message_blocks::split_research_progress(
            "[research] Research Progress - `a`b`"
        ),
        None
    );
}

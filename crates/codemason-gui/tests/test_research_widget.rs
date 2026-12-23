//! Tests for `codemason_gui::panels::research_widget` on its own: the rules
//! that make the card quiet. A run's steps become one row per phase, zero
//! counts are left out, a run that ended says how, and the card draws one
//! group node whose rail names the phase the run is in.

#[path = "support_material.rs"]
mod support_material;

use std::time::{Duration, Instant};

use codemason_app_core::research_progress::{ResearchProgress, SessionPhase, StepStatus};
use codemason_gui::material::stepper::StepState;
use codemason_gui::panels::research_widget::{
    BUILD_DECK_LABEL, CANCELLED_WORD, COMPLETE_WORD, CONTINUE_LABEL, COPY_ERROR_LABEL, CardAction,
    OPEN_FOLDER_LABEL, OPEN_REPORT_LABEL, Outcome, PHASES_LABEL, PhaseRow, RETRY_LABEL, STOP_LABEL,
    TOOL_LABEL, activity, counters, deadline_fraction, outcome, phase_rows, phase_title,
    progress_line, run_ui,
};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

/// A run that has reported setup done and is searching the web.
fn searching() -> ResearchProgress {
    let mut progress = ResearchProgress::new("rust-async", "async rust runtimes");
    progress.apply(SessionPhase::Setup, StepStatus::Done, "workspace ready");
    progress.apply(
        SessionPhase::Web,
        StepStatus::Started,
        "searching 12 queries",
    );
    progress
}

/// A run that has stopped: it captured its sources and finished.
fn finished() -> ResearchProgress {
    let mut progress = searching();
    progress.apply(SessionPhase::Web, StepStatus::Done, "3 sources captured");
    progress.finish(4, 0, 0, 0);
    progress
}

#[test]
fn test_research_widget_rows_are_one_per_phase() {
    let mut progress = searching();
    // Ten more reports, all in the synthesis phase a tiered run collapses its
    // pipeline steps onto.
    for step in 0..10 {
        progress.apply(
            SessionPhase::Synthesize,
            StepStatus::Started,
            format!("pipeline step: {step}"),
        );
    }
    let rows = phase_rows(&progress);
    assert_eq!(
        rows,
        vec![
            PhaseRow {
                phase: "setup",
                state: StepState::Done
            },
            // The run has moved on from the web phase into synthesis, so the web
            // node is finished rather than a second node ringing as current.
            PhaseRow {
                phase: "web",
                state: StepState::Done
            },
            PhaseRow {
                phase: "synthesize",
                state: StepState::Current
            },
        ]
    );
}

#[test]
fn test_research_widget_rows_keep_the_last_status_of_a_phase() {
    let mut progress = searching();
    progress.apply(SessionPhase::Web, StepStatus::Done, "3 sources captured");
    // The web phase keeps its finished state and does not gain a second row.
    assert_eq!(
        phase_rows(&progress),
        vec![
            PhaseRow {
                phase: "setup",
                state: StepState::Done
            },
            PhaseRow {
                phase: "web",
                state: StepState::Done
            },
        ]
    );
}

#[test]
fn test_research_widget_rows_are_in_run_order_whatever_order_they_arrive() {
    let mut progress = ResearchProgress::new("rust-async", "async rust");
    // A pipeline can report a later phase first when an earlier one is skipped.
    progress.apply(
        SessionPhase::Synthesize,
        StepStatus::Started,
        "synthesizing",
    );
    progress.apply(SessionPhase::Setup, StepStatus::Done, "workspace ready");
    progress.apply(SessionPhase::Assemble, StepStatus::Started, "assembling");
    let order: Vec<&str> = phase_rows(&progress).iter().map(|row| row.phase).collect();
    assert_eq!(order, vec!["setup", "synthesize", "assemble"]);
}

#[test]
fn test_research_widget_does_not_ring_a_phase_the_run_has_moved_past() {
    // What a real run reports: Setup starts, its options are stored separately
    // so no `Done` ever arrives for it, and Web starts next. Setup must not stay
    // current - the rail would ring it for the rest of the run and announce it.
    let mut progress = ResearchProgress::new("rust-async", "async rust");
    progress.apply(
        SessionPhase::Setup,
        StepStatus::Started,
        "resolving options",
    );
    progress.apply(SessionPhase::Web, StepStatus::Started, "searching");
    assert_eq!(
        phase_rows(&progress),
        vec![
            PhaseRow {
                phase: "setup",
                state: StepState::Done
            },
            PhaseRow {
                phase: "web",
                state: StepState::Current
            },
        ]
    );
}

#[test]
fn test_research_widget_rings_only_the_newest_open_phase() {
    // Gathering phases can overlap; the rail can only say where the run is, and
    // that is the phase it started most recently.
    let mut progress = ResearchProgress::new("rust-async", "async rust");
    progress.apply(SessionPhase::Web, StepStatus::Started, "searching");
    progress.apply(
        SessionPhase::Local,
        StepStatus::Started,
        "reading the corpus",
    );
    assert_eq!(
        phase_rows(&progress),
        vec![
            PhaseRow {
                phase: "web",
                state: StepState::Done
            },
            PhaseRow {
                phase: "local",
                state: StepState::Current
            },
        ]
    );
}

#[test]
fn test_research_widget_rings_nothing_once_the_run_has_stopped() {
    let mut progress = ResearchProgress::new("rust-async", "async rust");
    progress.apply(SessionPhase::Web, StepStatus::Started, "searching");
    progress.finish(3, 0, 0, 0);
    assert_eq!(
        phase_rows(&progress),
        vec![PhaseRow {
            phase: "web",
            state: StepState::Pending
        }]
    );
}

#[test]
fn test_research_widget_counts_leave_zeros_out() {
    let mut progress = searching();
    // Nothing fetched, failed or excluded yet: the card says nothing.
    assert_eq!(counters(&progress), Vec::<String>::new());
    progress.fetched_count = 12;
    assert_eq!(counters(&progress), vec!["12 fetched".to_string()]);
    progress.failed_count = 1;
    assert_eq!(
        counters(&progress),
        vec!["12 fetched".to_string(), "1 failed".to_string()]
    );
}

#[test]
fn test_research_widget_counts_name_the_report_once_it_is_written() {
    let mut progress = searching();
    progress.fetched_count = 12;
    progress.finish(40, 6, 1, 3);
    // The finished run counts sources, not fetches, and reads as English.
    assert_eq!(
        counters(&progress),
        vec![
            "40 sources".to_string(),
            "6 PDFs".to_string(),
            "1 YouTube video".to_string(),
        ]
    );
}

#[test]
fn test_research_widget_outcome_says_how_a_run_ended() {
    let mut progress = searching();
    assert_eq!(outcome(&progress), Outcome::Running);
    progress.finish(4, 0, 0, 0);
    assert_eq!(outcome(&progress), Outcome::Complete);

    // A run that failed reports an error as its last step.
    let mut failed = searching();
    failed.apply(
        SessionPhase::Finalize,
        StepStatus::Error,
        "rust-async failed: provider unreachable",
    );
    failed.fail();
    assert_eq!(outcome(&failed), Outcome::Failed);

    // `/research cluster` finishes without a source count; that is not a
    // failure.
    let mut cluster = ResearchProgress::new("concepts", "concepts").completing_at_finalize();
    cluster.apply(
        SessionPhase::Finalize,
        StepStatus::Done,
        "wrote CONCEPTS.md",
    );
    assert_eq!(outcome(&cluster), Outcome::Complete);
}

#[test]
fn test_research_widget_activity_is_the_last_detail_on_one_line() {
    let mut progress = searching();
    assert_eq!(activity(&progress), "searching 12 queries");
    // Only the first line: a multi-line detail must not grow the card.
    progress.apply(
        SessionPhase::Web,
        StepStatus::Started,
        "line one\nline two\nline three",
    );
    assert_eq!(activity(&progress), "line one");
    // Before any report the card still says something.
    assert_eq!(
        activity(&ResearchProgress::new("fresh", "topic")),
        "Starting"
    );
}

#[test]
fn test_research_widget_deadline_fraction_measures_the_window() {
    let now = Instant::now();
    let deadline = now + Duration::from_secs(100);
    // 100 of 200 seconds left is half the window gone.
    assert!((deadline_fraction(deadline, 200, now) - 0.5).abs() < 0.01);
    // An expired deadline is all of it.
    assert!((deadline_fraction(now, 200, now) - 1.0).abs() < 0.01);
    // A window of no seconds cannot be divided.
    assert!((deadline_fraction(deadline, 0, now) - 1.0).abs() < 0.01);
}

#[test]
fn test_research_widget_phase_titles_are_readable() {
    assert_eq!(phase_title("setup"), "Setup");
    assert_eq!(phase_title("synthesize"), "Synthesis");
    assert_eq!(phase_title("supervisor_delegate"), "Research");
    // An unknown phase is shown as it is rather than dropped.
    assert_eq!(phase_title("future_phase"), "future_phase");
}

/// R-30: a running card draws its rail with the current phase, and a line
/// saying how far the run has got. (Before R-30 a running card drew no rail;
/// the plan changed that rule, so this test replaced the one pinning it.)
#[test]
fn test_research_widget_draws_one_group_and_the_rail_while_running() {
    let palette = support_material::palette();
    let mut progress = searching();
    progress.queries_total = Some(20);
    progress.queries_done = 12;
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    harness.get_by_role_and_label(Role::Group, &format!("{TOOL_LABEL} rust-async"));
    assert!(
        harness.query_by_label_contains(PHASES_LABEL).is_some(),
        "a running card carries its rail"
    );
    assert!(
        harness
            .query_by_label_contains("phase 2/7 - 12/20 queries")
            .is_some(),
        "a running card says how far the run has got"
    );
}

/// R-30: the progress line counts the phase along the run's mode, states
/// queries once the topic is decomposed, and the time since the run began.
#[test]
fn test_research_widget_progress_line_states_phase_queries_and_time() {
    let mut progress = searching();
    let start = progress.started_at;
    assert_eq!(
        progress_line(&progress, start + Duration::from_secs(5)),
        "phase 2/7 - 5s"
    );
    progress.queries_total = Some(20);
    progress.queries_done = 12;
    assert_eq!(
        progress_line(&progress, start + Duration::from_secs(192)),
        "phase 2/7 - 12/20 queries - 3m12s"
    );
    let mut supervisor = ResearchProgress::new("s", "t");
    supervisor.apply(
        SessionPhase::SupervisorPlan,
        StepStatus::Started,
        "planning",
    );
    let start = supervisor.started_at;
    assert_eq!(progress_line(&supervisor, start), "phase 2/5 - 0s");
}

#[test]
fn test_research_widget_draws_no_log_until_it_is_opened() {
    let palette = support_material::palette();
    let progress = finished();
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    // The card is quiet: the two steps are behind one row.
    harness.get_by_role_and_label(Role::ListItem, "2 steps");
    assert!(harness.query_by_label_contains("workspace ready").is_none());
    assert!(
        harness
            .query_by_label_contains("3 sources captured")
            .is_some()
    );
}

#[test]
fn test_research_widget_draws_a_completed_run_as_complete() {
    let palette = support_material::palette();
    let progress = finished();
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    harness.get_by_label(COMPLETE_WORD);
    harness.get_by_label("4 sources");
    // No node is left turning on a finished card: every step is done, so the
    // rail counts them.
    harness.get_by_role_and_label(
        Role::ProgressIndicator,
        &format!("{PHASES_LABEL}: 2 of 2 done"),
    );
}

/// R-20: a run closed by a cancel reads as cancelled, not complete or failed.
#[test]
fn test_research_widget_outcome_reads_a_cancel_as_cancelled() {
    let mut progress = searching();
    progress.apply(
        SessionPhase::Finalize,
        StepStatus::Skipped,
        "rust-async cancelled; sources gathered so far are kept",
    );
    progress.fail();
    assert_eq!(outcome(&progress), Outcome::Cancelled);
}

/// R-20: a running card carries a Stop button whose click `run_ui` reports;
/// a stopped card has none and says how it ended.
#[test]
fn test_research_widget_stop_button_reports_a_click_while_running() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let palette = support_material::palette();
    let progress = searching();
    let stopped = Arc::new(AtomicBool::new(false));
    let seen = stopped.clone();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            if run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            ) == Some(CardAction::Stop)
            {
                seen.store(true, Ordering::SeqCst);
            }
        });
    harness.get_by_label(STOP_LABEL).click();
    harness.run();
    assert!(
        stopped.load(Ordering::SeqCst),
        "the click reached the caller"
    );

    let palette = support_material::palette();
    let mut cancelled = searching();
    cancelled.apply(SessionPhase::Finalize, StepStatus::Skipped, "cancelled");
    cancelled.fail();
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &cancelled,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    assert!(
        harness.query_by_label(STOP_LABEL).is_none(),
        "no Stop once it ended"
    );
    harness.get_by_label(CANCELLED_WORD);
}

/// R-20 review: a cancelled deck run reads as cancelled.
#[test]
fn test_research_widget_outcome_reads_a_cancelled_deck_as_cancelled() {
    let mut progress = ResearchProgress::new("deck", "deck");
    let mut deck = codemason_app_core::deck_progress::DeckTracker::new();
    deck.cancel();
    progress.deck = Some(deck);
    assert_eq!(outcome(&progress), Outcome::Cancelled);
}

/// R-26: a card whose log is collapsed does not build the log's text.
#[test]
fn test_research_widget_collapsed_log_is_not_built() {
    let palette = support_material::palette();
    let progress = finished();
    assert!(!progress.steps.is_empty(), "the fixture has a log");
    let before = codemason_gui::panels::research_widget::record_builds();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 320.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    for _ in 0..5 {
        harness.run();
    }
    assert_eq!(
        codemason_gui::panels::research_widget::record_builds(),
        before,
        "five frames with the log collapsed build no log text"
    );
}

/// Draw `progress`'s card and record the last action it reported.
fn card_harness(
    progress: ResearchProgress,
) -> (
    egui_kittest::Harness<'static>,
    std::sync::Arc<std::sync::Mutex<Option<CardAction>>>,
) {
    let palette = support_material::palette();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = seen.clone();
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 420.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            if let Some(action) = run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            ) {
                *slot.lock().expect("slot") = Some(action);
            }
        });
    (harness, seen)
}

/// R-31: a finished card offers its next steps, and a click reaches the caller.
#[test]
fn test_research_widget_complete_card_offers_next_steps() {
    let (mut harness, seen) = card_harness(finished());
    harness.get_by_label(OPEN_REPORT_LABEL);
    harness.get_by_label(OPEN_FOLDER_LABEL);
    harness.get_by_label(BUILD_DECK_LABEL).click();
    harness.run();
    assert_eq!(*seen.lock().expect("slot"), Some(CardAction::BuildDeck));
    assert!(harness.query_by_label(RETRY_LABEL).is_none());
}

/// R-31: a failed card states its error in full on an error banner, with Retry
/// (when it recorded a `/research` command) and Copy error.
#[test]
fn test_research_widget_failed_card_states_the_error_with_retry_and_copy() {
    let reason = format!(
        "synthesis failed: {}",
        "provider refused the request ".repeat(8).trim_end()
    );
    let mut progress = searching().with_invocation("/research create rust-async async");
    progress.apply(SessionPhase::Synthesize, StepStatus::Error, reason.clone());
    progress.fail();
    let (mut harness, seen) = card_harness(progress);
    harness.get_by_role_and_label(Role::Alert, &reason);
    harness.get_by_label(RETRY_LABEL);
    harness.get_by_label(COPY_ERROR_LABEL).click();
    harness.run();
    assert_eq!(
        *seen.lock().expect("slot"),
        Some(CardAction::CopyError(reason)),
        "Copy error carries the whole reason"
    );

    // A run with no recorded /research command cannot be replayed.
    let mut bare = searching();
    bare.apply(SessionPhase::Web, StepStatus::Error, "boom");
    bare.fail();
    let (harness, _) = card_harness(bare);
    assert!(harness.query_by_label(RETRY_LABEL).is_none());
    harness.get_by_label(COPY_ERROR_LABEL);
}

/// R-31: a failed deck run states its reason on the error banner too, not as
/// `palette.error` text.
#[test]
fn test_research_widget_failed_deck_uses_the_error_banner() {
    let mut progress = ResearchProgress::new("deck", "deck");
    let mut deck = codemason_app_core::deck_progress::DeckTracker::new();
    deck.failure = Some("no dated reports to compare".to_string());
    deck.finished = true;
    progress.deck = Some(deck);
    let (harness, _) = card_harness(progress);
    harness.get_by_role_and_label(Role::Alert, "no dated reports to compare");
}

/// PR #242 review: the topic's decomposition is a step of the web phase, not
/// its end, so the progress line stays on the web phase while it searches.
#[test]
fn test_research_widget_decomposition_keeps_the_web_phase_current() {
    let mut progress = searching();
    progress.apply(
        SessionPhase::Web,
        StepStatus::Done,
        "decomposed into 2 queries:\n  - a\n  - b",
    );
    let start = progress.started_at;
    assert_eq!(
        progress_line(&progress, start),
        "phase 2/7 - 0/2 queries - 0s"
    );
}

/// PR #242 review: a card's next steps take the keyboard focus, and Enter on
/// the focused one presses it.
#[test]
fn test_research_widget_card_actions_are_reachable_from_the_keyboard() {
    let (mut harness, seen) = card_harness(finished());
    harness.get_by_label(BUILD_DECK_LABEL).focus();
    harness.run();
    assert!(
        harness.get_by_label(BUILD_DECK_LABEL).is_focused(),
        "Build deck is in the Tab ring"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*seen.lock().expect("slot"), Some(CardAction::BuildDeck));
}

/// R-42: a card's marker is drawn in the theme's Material roles - the check in
/// `tertiary`, the cross in `error` - not the legacy `success` and `error`
/// colours, on a light and a dark theme alike.
#[test]
fn test_research_widget_marker_uses_material_roles_in_light_and_dark() {
    use codemason_app_core::theme_tokens::ThemeCatalog;
    use codemason_gui::palette::{Palette, rgb};
    use codemason_gui::panels::research_widget::marker_colour;
    let catalog = ThemeCatalog::builtin();
    for name in ["document-light", "document-dark"] {
        let palette = Palette::from_tokens(&catalog.get(name).expect("built-in theme"));
        let m3 = &palette.m3;
        assert_eq!(
            marker_colour(Outcome::Complete, &palette),
            rgb(m3.tertiary),
            "{name}"
        );
        assert_eq!(
            marker_colour(Outcome::Failed, &palette),
            rgb(m3.error),
            "{name}"
        );
        assert_eq!(
            marker_colour(Outcome::Cancelled, &palette),
            rgb(m3.on_surface_variant),
            "{name}"
        );
    }
}

/// R-55: a stopped (cancelled) or failed card of a run that worked on an item
/// offers Continue, and a click reaches the caller; a deck or cluster card,
/// which leaves nothing to continue, does not.
#[test]
fn test_research_widget_stopped_and_failed_cards_offer_continue() {
    let mut cancelled = searching().with_invocation("/research create rust-async async");
    cancelled.apply(
        SessionPhase::Finalize,
        StepStatus::Skipped,
        "rust-async cancelled; sources gathered so far are kept",
    );
    cancelled.fail();
    assert_eq!(outcome(&cancelled), Outcome::Cancelled);
    let (mut harness, seen) = card_harness(cancelled);
    harness.get_by_label(CONTINUE_LABEL).click();
    harness.run();
    assert_eq!(*seen.lock().expect("slot"), Some(CardAction::Continue));

    let mut failed = searching().with_invocation("/research continue rust-async");
    failed.apply(SessionPhase::Synthesize, StepStatus::Error, "boom");
    failed.fail();
    let (harness, _) = card_harness(failed);
    harness.get_by_label(CONTINUE_LABEL);

    let mut cluster = searching().with_invocation("/research cluster rust-async");
    cluster.apply(SessionPhase::Web, StepStatus::Error, "boom");
    cluster.fail();
    let (harness, _) = card_harness(cluster);
    assert!(harness.query_by_label(CONTINUE_LABEL).is_none());

    let (harness, _) = card_harness(finished());
    assert!(
        harness.query_by_label(CONTINUE_LABEL).is_none(),
        "a complete card has its own next steps"
    );
}

/// R-56: over 100 frames a running card builds its log text only while the
/// log is open, and then at most once per frame: the work does not grow with
/// the frames already drawn.
#[test]
fn test_research_widget_log_work_stays_flat_over_100_frames() {
    let palette = support_material::palette();
    let mut progress = searching();
    for n in 0..50 {
        progress.apply(SessionPhase::Web, StepStatus::Started, format!("query {n}"));
    }
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 420.0))
        .build_ui(move |ui| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            run_ui(
                ui,
                &palette,
                &progress,
                None,
                &mut markdown,
                std::path::Path::new("."),
            );
        });
    let builds = codemason_gui::panels::research_widget::record_builds;
    let before = builds();
    for _ in 0..100 {
        harness.run();
    }
    assert_eq!(builds() - before, 0, "a collapsed log is never built");

    harness.get_by_role(Role::ListItem).click();
    harness.run();
    let opened = builds();
    for _ in 0..100 {
        harness.run();
    }
    let per_frame = (builds() - opened) as f64 / 100.0;
    assert!(
        per_frame <= 1.0,
        "an open log is built at most once per frame: {per_frame}"
    );
}

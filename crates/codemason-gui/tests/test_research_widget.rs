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

// -- The card of a run that reports its stages ---------------------------------

use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{RecipePlan, ResearchKind};
use codemason_gui::panels::research_widget::{
    OPEN_COMPARISON_LABEL, OPEN_NEWSLETTER_LABEL, REVIEW_LIST_LABEL, SCHEDULE_LABEL, STOPPED_WORD,
    WAITING_WORD, can_continue, now_line, run_ui_at, step_line,
};
use codemason_research::recipe::{RecipeEvent, StageState};
use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;

#[path = "support_research_runs.rs"]
mod runs;

/// The smallest window, less the transcript's margin above and at the sides.
const NARROW: egui::Vec2 = egui::vec2(560.0, 404.0);

/// What a drawn card holds: the action clicked last.
type Clicked = Option<CardAction>;

/// The card of `run` at `now` in a pane of `size`.
fn card_in(
    size: egui::Vec2,
    run: ResearchProgress,
    review: Option<PendingReview>,
    now: Instant,
) -> Harness<'static, Clicked> {
    let palette = support_material::palette();
    let mut harness = support_material::builder().with_size(size).build_ui_state(
        move |ui, clicked: &mut Clicked| {
            let mut markdown = egui_commonmark::CommonMarkCache::default();
            let root = std::path::Path::new(".");
            let action = run_ui_at(
                ui,
                &palette,
                &run,
                review.as_ref(),
                &mut markdown,
                root,
                now,
            );
            if action.is_some() {
                *clicked = action;
            }
        },
        None,
    );
    harness.run_steps(3);
    harness
}

fn card(run: ResearchProgress) -> Harness<'static, Clicked> {
    let (run, now) = runs::after(run, 192, 1);
    card_in(egui::vec2(800.0, 600.0), run, None, now)
}

fn says(harness: &Harness<'_, Clicked>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

fn says_part(harness: &Harness<'_, Clicked>, part: &str) -> bool {
    harness.query_all_by_label_contains(part).next().is_some()
}

/// The labels of the buttons on the card.
fn buttons(harness: &Harness<'_, Clicked>) -> Vec<String> {
    let nodes = harness.query_all_by_role(Role::Button);
    nodes
        .filter_map(|node| node.accesskit_node().label())
        .collect()
}

fn review_of(run: &ResearchProgress) -> PendingReview {
    PendingReview {
        name: run.name.clone(),
        topic: run.topic.clone(),
        plan: RecipePlan {
            kind: run.kind,
            ranked_by: String::new(),
            alternatives: Vec::new(),
            also_seen: Vec::new(),
            item_kind: String::new(),
            properties: Vec::new(),
        },
        deadline: None,
        session_id: run.session_id.clone(),
    }
}

/// `run`, waiting in its Your check stage.
fn at_the_check() -> ResearchProgress {
    let mut run = runs::begun(ResearchKind::Compare, "suvs", "small SUVs");
    runs::reach(&mut run, 2);
    run
}

#[test]
fn test_card_shows_step_rows_and_tallies() {
    let harness = card(runs::comparison());
    let heading = "Comparison: small-suvs-uk";
    harness.get_by_role_and_label(Role::Group, heading);
    assert!(!says_part(&harness, TOOL_LABEL));
    assert!(says(&harness, "Standard"), "the depth");
    assert!(says(&harness, "Step 4 of 7: researching 5 alternatives"));
    assert!(says(&harness, "3m 12s"));
    for row in [
        "Ford Puma: done, 6 pages, 8 of 8",
        "Nissan Juke: reading, 4 pages, 5 of 8",
        "Kia Niro: searching, 1 page, 0 of 8",
        "MG ZS: waiting",
    ] {
        assert!(says(&harness, row), "{row}");
    }
    // The nought is left out.
    assert!(says(
        &harness,
        "38 pages read - 2 pages failed - 3 not allowed by the site - 1 page not read, its \
         site's rules could not be checked - 13 values found - 1 conflict"
    ));
    assert!(says(&harness, "Now: reading cars.example"));
    let rail = harness.get_by_label_contains("step 4 of 7 - Research");
    let rail = rail.accesskit_node().label().unwrap_or_default();
    assert!(
        rail.contains("Understand done") && rail.contains("Write to come"),
        "every state has a name: {rail}"
    );
}

#[test]
fn test_every_type_has_its_name_and_steps() {
    let tracker = card(runs::tracker());
    tracker.get_by_role_and_label(Role::Group, "Tracker: ai-models");
    assert!(says(
        &tracker,
        "Step 4 of 6: re-checking items not seen this time"
    ));
    assert!(says(&tracker, "7 of 11"));
    let report = card(runs::report());
    report.get_by_role_and_label(Role::Group, "Report: rust-async");
    assert!(says(&report, "Step 2 of 5: searching and reading"));
    // A page that its site closed is counted once.
    assert!(says(
        &report,
        "24 pages read - 1 page failed - 2 not allowed by the site"
    ));
}

/// The time limit of a report's web search is known, and is shown while it runs.
#[test]
fn test_a_report_says_when_its_web_search_stops() {
    let mut run = runs::report();
    let start = "pipeline step: web_phase_start (web phase deadline: 300s)";
    run.apply(SessionPhase::Web, StepStatus::Started, start);
    let (mut run, now) = runs::after(run, 65, 1);
    // By the clock of the test, which may be ahead of the real one.
    run.web_phase_deadline = Some(now + Duration::from_secs(235));
    let size = egui::vec2(800.0, 600.0);
    let harness = card_in(size, run.clone(), None, now);
    let line = "Web search stops in 3m 55s at the latest";
    assert!(says(&harness, line));
    let harness = card_in(size, run.clone(), None, now + Duration::from_secs(236));
    assert!(!says_part(&harness, "Web search stops"));
    // The search is over before its time.
    runs::stage(&mut run, 1, StageState::Done, (0, 0));
    runs::stage(&mut run, 2, StageState::Running, (0, 0));
    assert!(!says_part(
        &card_in(size, run, None, now),
        "Web search stops"
    ));
}

#[test]
fn test_quiet_run_says_what_it_waits_for() {
    let mut run = runs::comparison();
    runs::now_doing(&mut run, "scoring Boot space", true);
    let line = |quiet| {
        let (run, now) = runs::after(run.clone(), 192, quiet);
        now_line(&run, now)
    };
    assert_eq!(line(19).as_deref(), Some("Now: scoring Boot space"));
    let waits = "Waiting for the model: scoring Boot space (34 s)";
    assert_eq!(line(34).as_deref(), Some(waits));
    let (quiet, now) = runs::after(run.clone(), 192, 34);
    let harness = card_in(egui::vec2(800.0, 600.0), quiet, None, now);
    assert!(says(&harness, waits));
    let minutes = "Waiting for the model: scoring Boot space (1m 35s)";
    assert_eq!(line(95).as_deref(), Some(minutes));
}

/// A quiet run that does not wait for the model says no more than is known.
#[test]
fn test_a_quiet_run_never_waits_for_nothing() {
    let line = |text: &str, waiting| {
        let mut run = runs::comparison();
        runs::now_doing(&mut run, text, waiting);
        let (run, now) = runs::after(run, 192, 34);
        now_line(&run, now)
    };
    let reading = line("reading cars.example", false);
    let expected = "Nothing new for 34 s. Last: reading cars.example";
    assert_eq!(reading.as_deref(), Some(expected));
    assert_eq!(line("", false).as_deref(), Some("Nothing new for 34 s"));
    let model = line("", true);
    assert_eq!(model.as_deref(), Some("Waiting for the model (34 s)"));
}

#[test]
fn test_card_shows_no_percentage() {
    for run in [runs::comparison(), runs::tracker(), runs::report()] {
        let harness = card(run);
        assert!(!says_part(&harness, "%"));
        assert!(!says_part(&harness, " left"), "no guessed finish time");
    }
}

#[test]
fn test_failed_row_shows_its_reason_and_the_run_goes_on() {
    let run = runs::comparison();
    assert_eq!(outcome(&run), Outcome::Running);
    let harness = card(run);
    assert!(says(
        &harness,
        "Seat Arona: failed, the web could not be searched"
    ));
    assert!(says_part(&harness, "Step 4 of 7"));
    assert!(says(&harness, STOP_LABEL));
    assert!(!says(&harness, RETRY_LABEL) && !says(&harness, FAILED_WORD_ON_BADGE));
}

/// The word of a failed run's badge.
const FAILED_WORD_ON_BADGE: &str = codemason_gui::panels::research_widget::FAILED_WORD;

#[test]
fn test_finished_card_buttons_per_type() {
    let best = "Best: Ford Puma, 8.1 of 10. Next: Kia Niro, 7.8";
    let findings = "20 findings from 145 sources";
    let news = "4 added, 2 changed, 1 removed, 3 not confirmed";
    let report = "RESEARCH-2026-12-24.md";
    let cases = [
        (
            runs::finished_comparison(),
            best,
            vec![OPEN_COMPARISON_LABEL, OPEN_FOLDER_LABEL],
            CardAction::OpenComparison,
        ),
        (
            runs::finished(runs::tracker(), news, Some("UPDATE-2026-12-24.md")),
            news,
            vec![OPEN_NEWSLETTER_LABEL, SCHEDULE_LABEL, OPEN_FOLDER_LABEL],
            CardAction::OpenNewsletter,
        ),
        // The first run of a tracker writes no newsletter.
        (
            runs::finished(runs::tracker(), "Now tracking 9 items", Some(report)),
            "Now tracking 9 items",
            vec![OPEN_REPORT_LABEL, SCHEDULE_LABEL, OPEN_FOLDER_LABEL],
            CardAction::OpenReport,
        ),
        (
            runs::finished_report(20, 145),
            findings,
            vec![OPEN_REPORT_LABEL, BUILD_DECK_LABEL, OPEN_FOLDER_LABEL],
            CardAction::OpenReport,
        ),
    ];
    for (run, line, labels, action) in cases {
        let mut harness = card(run);
        assert!(says(&harness, line), "{line}");
        assert!(says(&harness, COMPLETE_WORD));
        assert!(!says_part(&harness, "Step ") && !says_part(&harness, "Now: "));
        assert_eq!(buttons(&harness), labels, "{line}");
        harness.get_by_label(labels[0]).click();
        harness.run_steps(2);
        assert_eq!(harness.state(), &Some(action), "{line}");
    }
    let run = runs::finished(runs::tracker(), news, Some("UPDATE-2026-12-24.md"));
    let mut harness = card(run);
    harness.get_by_label(SCHEDULE_LABEL).click();
    harness.run_steps(2);
    assert_eq!(harness.state(), &Some(CardAction::Schedule));
}

#[test]
fn test_twelve_rows_fit_the_smallest_window() {
    let (run, now) = runs::after(runs::twelve(), 192, 1);
    let harness = card_in(NARROW, run, None, now);
    let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, NARROW);
    let mut bottom = 0.0;
    for at in 1..=12 {
        let name = format!("Family Estate {at} Hybrid");
        let row = harness.get_by_label_contains(&name);
        let rect = row.rect();
        assert!(pane.contains_rect(rect), "{at}: {rect:?}");
        assert!(rect.top() >= bottom, "{at}: {rect:?} from {bottom}");
        bottom = rect.bottom();
    }
    assert!(says_part(
        &harness,
        "5 Hybrid Touring: failed, the web could not be searched"
    ));
    // What the run does now is in the window with them.
    let now = harness.get_by_label("Now: reading example.com").rect();
    assert!(pane.contains_rect(now), "{now:?}");
    let stop = harness.get_by_label(STOP_LABEL).rect();
    assert!(pane.contains_rect(stop), "{stop:?}");

    // Also when the run has something to say about its list.
    let mut run = runs::twelve();
    runs::skip(&mut run, 1, "you named them");
    runs::note(
        &mut run,
        "You named 14 alternatives; the first 12 were used.",
    );
    let (run, now) = runs::after(run, 192, 1);
    let harness = card_in(NARROW, run, None, now);
    let last = harness
        .get_by_label_contains("Family Estate 12 Hybrid")
        .rect();
    assert!(pane.contains_rect(last), "{last:?}");
    let now = harness.get_by_label("Now: reading example.com").rect();
    assert!(pane.contains_rect(now), "{now:?}");
    assert!(says_part(&harness, "the first 12 were used"));
    assert!(says(&harness, "Skipped Find alternatives: you named them"));
}

#[test]
fn test_a_stopped_run_reads_stopped() {
    let run = runs::stopped(runs::comparison());
    assert!(!can_continue(&run));
    let harness = card(run);
    assert!(says(&harness, STOPPED_WORD));
    assert!(!says(&harness, CANCELLED_WORD) && !says(&harness, FAILED_WORD_ON_BADGE));
    assert!(says(&harness, "Stopped at step 4 of 7: Research"));
    assert!(!says(&harness, STOP_LABEL) && !says(&harness, CONTINUE_LABEL));
    let rail = harness.get_by_label_contains("step 4 of 7 - Research");
    let rail = rail.accesskit_node().label().unwrap_or_default();
    assert!(
        rail.contains("Research stopped, Fill gaps to come"),
        "{rail}"
    );
    // What to do next: `create` is refused now that there is an item.
    assert!(says(
        &harness,
        "To run it again, type /research update small-suvs-uk"
    ));
    let tracker = card(runs::stopped(runs::tracker()));
    assert!(says(
        &tracker,
        "To run it again, type /research update ai-models"
    ));
    // The item is still a report, which update alone would run.
    let line = "/research update rust --type track --property Price";
    let mut converted = runs::begun(ResearchKind::Track, "rust", "rust").with_invocation(line);
    runs::reach(&mut converted, 1);
    let converted = card(runs::stopped(converted));
    assert!(says(&converted, &format!("To run it again, type {line}")));
    assert!(!says_part(&card(runs::stopped(runs::report())), "again"));
    // A report picks up where it stopped.
    let mut harness = card(runs::stopped(runs::report()));
    harness.get_by_label(CONTINUE_LABEL).click();
    harness.run_steps(2);
    assert_eq!(harness.state(), &Some(CardAction::Continue));
}

#[test]
fn test_a_failed_run_says_why_and_offers_retry() {
    let why = "no pages could be read";
    let mut harness = card(runs::without_pages());
    assert!(says(&harness, FAILED_WORD_ON_BADGE));
    assert!(says(&harness, "Failed at step 4 of 7: Research"));
    harness.get_by_role_and_label(Role::Alert, why);
    assert_eq!(buttons(&harness), [RETRY_LABEL, COPY_ERROR_LABEL]);
    harness.get_by_label(RETRY_LABEL).click();
    harness.run_steps(2);
    assert_eq!(harness.state(), &Some(CardAction::Retry));
    harness.get_by_label(COPY_ERROR_LABEL).click();
    harness.run_steps(2);
    let whole = format!("small-suvs-uk failed: {why}");
    assert_eq!(harness.state(), &Some(CardAction::CopyError(whole)));
}

/// The error of a provider can be a whole web page: the card shows its text.
#[test]
fn test_a_long_error_is_shown_as_short_text() {
    let page = format!(
        "<html><body><h1>502</h1>{}</body></html>",
        "x ".repeat(5000)
    );
    let harness = card(runs::failed(runs::comparison(), &page));
    let banner = harness.get_by_role(Role::Alert);
    let label = banner.accesskit_node().label().unwrap_or_default();
    assert!(label.starts_with("502 x x"), "{label}");
    assert!(label.chars().count() <= 200);
}

#[test]
fn test_a_waiting_list_check_keeps_its_button_and_clock() {
    let run = at_the_check();
    assert_eq!(
        step_line(&run).as_deref(),
        Some("Step 3 of 7: waiting for your check")
    );
    let review = review_of(&run);
    let (run, now) = runs::after(run, 100, 60);
    let mut harness = card_in(NARROW, run, Some(review), now);
    assert!(says(&harness, WAITING_WORD));
    assert!(says(&harness, "Waiting for you."));
    assert!(!says_part(&harness, "Nothing new"), "it is no silence");
    harness.get_by_label(REVIEW_LIST_LABEL).click();
    harness.run_steps(2);
    assert_eq!(harness.state(), &Some(CardAction::ReviewList));
}

/// The engine ends the stage in which it asks; the run is alive all the same.
#[test]
fn test_an_open_question_is_not_a_failure() {
    let mut run = runs::begun(ResearchKind::Report, "rust", "rust");
    runs::reach(&mut run, 0);
    runs::ask(&mut run, "Which part of rust?");
    let harness = card(run.clone());
    assert!(says(&harness, "Waiting for your answer"));
    assert!(says(
        &harness,
        "The run goes on when you answer its question in this conversation."
    ));
    assert!(says(&harness, STOP_LABEL));
    assert!(!says_part(&harness, "ailed"));
    // The answer starts the stages over.
    let labels = runs::REPORT.iter().map(ToString::to_string).collect();
    run.apply_recipe(RecipeEvent::Stages { labels });
    assert!(!says_part(&card(run), "your answer"));
}

/// A run that was stopped, or that failed, has ended its stages while it still
/// settles its item. It has no question.
#[test]
fn test_a_run_that_is_ending_asks_nothing() {
    for (run, why) in [
        (runs::comparison(), "research run was cancelled"),
        (runs::tracker(), "the model is down"),
        (runs::report(), "research run was cancelled"),
    ] {
        let mut run = run;
        let step = run.recipe.as_ref().and_then(|recipe| recipe.step());
        let (step, ..) = step.expect("a step");
        run.apply_recipe(RecipeEvent::stage(step - 1, StageState::Failed, why));
        let harness = card(run);
        assert!(!says_part(&harness, "answer"), "{why}");
        assert!(says(&harness, "Ending the run"), "{why}");
    }
}

/// Why steps were left out is on the card, and in the name of the rail.
#[test]
fn test_a_skipped_step_says_why() {
    let mut run = runs::begun(ResearchKind::Compare, "suvs", "small SUVs");
    for step in 0..3 {
        runs::skip(&mut run, step, "the saved list is used");
    }
    runs::reach_from(&mut run, 3, 4);
    runs::skip(&mut run, 4, "the web time was over");
    runs::reach_from(&mut run, 5, 5);
    let harness = card(run);
    assert!(says(
        &harness,
        "Skipped Understand, Find alternatives and Your check: the saved list is used"
    ));
    assert!(says(&harness, "Skipped Fill gaps: the web time was over"));
    let rail = harness.get_by_label_contains("step 6 of 7 - Score");
    let rail = rail.accesskit_node().label().unwrap_or_default();
    assert!(
        rail.contains("Your check skipped (the saved list is used)")
            && rail.contains("Fill gaps skipped (the web time was over)"),
        "{rail}"
    );
    // One that the run passed without a reason says no more than that.
    let mut run = runs::begun(ResearchKind::Report, "rust", "rust");
    runs::skip(&mut run, 0, "");
    runs::reach_from(&mut run, 1, 1);
    let harness = card(run);
    assert!(!says_part(&harness, "Skipped Plan"));
    assert!(says_part(&harness, "Plan skipped, Search under way"));
}

/// A list that was cut is told while the run goes on and after it.
#[test]
fn test_the_card_says_what_was_left_out_of_the_list() {
    let used = "You named 14 alternatives; the first 12 were used.";
    let cut = "A comparison holds 12 alternatives, so these were left out: MG ZS, Seat Arona.";
    let told = |mut run: ResearchProgress| {
        runs::note(&mut run, used);
        runs::note(&mut run, cut);
        run
    };
    for run in [
        told(runs::comparison()),
        told(runs::finished_comparison()),
        runs::stopped(told(runs::comparison())),
        runs::failed(told(runs::comparison()), "the model is down"),
    ] {
        let harness = card(run);
        assert!(says(&harness, used) && says(&harness, cut));
    }
}

#[test]
fn test_only_a_report_can_be_continued() {
    for (kind, expected) in [
        (ResearchKind::Report, true),
        (ResearchKind::Compare, false),
        (ResearchKind::Track, false),
    ] {
        assert_eq!(can_continue(&runs::begun(kind, "n", "t")), expected);
    }
}

/// The card's own marker turns once a second and asks for no more, and a card
/// that has ended asks for nothing.
#[test]
fn test_a_live_card_is_drawn_once_a_second() {
    let delay = |run: ResearchProgress| {
        let harness = card(run);
        let output = harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT);
        output.expect("the window").repaint_delay
    };
    for run in [runs::comparison(), runs::tracker(), at_the_check()] {
        let delay = delay(run);
        assert!(
            (Duration::from_millis(900)..=Duration::from_secs(1)).contains(&delay),
            "{delay:?}"
        );
    }
    for run in [
        runs::finished(runs::comparison(), "Best: Ford Puma", None),
        runs::stopped(runs::comparison()),
        runs::failed(runs::comparison(), "no"),
    ] {
        assert!(delay(run) > Duration::from_secs(3600));
    }
}

//! Pictures of the progress card of a research run and of the status bar's chip,
//! for a person to review. See `screenshots.rs` for how they are made and where
//! they go. Every name and number is made up.

#[path = "support_research_runs.rs"]
mod runs;
#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{RecipePlan, ResearchKind};
use codemason_app_core::research_progress::ResearchProgress;
use codemason_gui::panels::research_widget::run_ui_at;
use codemason_gui::panels::status_bar::status_bar_ui;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

const TASK: u8 = 16;

/// The list of `run`, with `left` seconds on its clock.
fn review(run: &ResearchProgress, left: u64) -> PendingReview {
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
        deadline: Some(Instant::now() + Duration::from_secs(left)),
        session_id: run.session_id.clone(),
    }
}

/// Picture the card of `run`, `secs` after its start and silent for `quiet`
/// seconds, in both themes at the normal size and in the dark one at the
/// smallest.
fn pictures(state: &str, run: &ResearchProgress, (secs, quiet): (u64, u64), waits: bool) {
    for (size, theme, suffix) in [
        (NORMAL, Theme::Dark, ""),
        (NORMAL, Theme::Light, ""),
        (SMALLEST, Theme::Dark, "-small"),
    ] {
        let (run, now) = runs::after(run.clone(), secs, quiet);
        let review = waits.then(|| {
            let mut review = review(&run, 0);
            review.deadline = Some(now + Duration::from_secs(252));
            review
        });
        let mut markdown = egui_commonmark::CommonMarkCache::default();
        let draw = move |ui: &mut egui::Ui, palette: &codemason_gui::palette::Palette| {
            // The transcript's margins.
            egui::Frame::new().inner_margin(16.0).show(ui, |ui| {
                let root = Path::new(".");
                run_ui_at(ui, palette, &run, review.as_ref(), &mut markdown, root, now);
            });
        };
        let path = picture(
            TASK,
            &format!("card-{state}{suffix}"),
            size,
            theme,
            draw,
            |_| {},
        );
        assert!(path.is_file(), "{}", path.display());
    }
}

#[test]
fn test_picture_card_comparison_running() {
    pictures("comparison-running", &runs::comparison(), (192, 1), false);
}

#[test]
fn test_picture_card_comparison_quiet() {
    let mut run = runs::comparison();
    runs::now_doing(&mut run, "scoring Boot space", true);
    pictures("comparison-quiet", &run, (226, 34), false);
}

#[test]
fn test_picture_card_waiting_for_the_check() {
    let mut run = runs::begun(
        ResearchKind::Compare,
        "small-suvs-uk",
        "compare the top 5 small SUVs on the market in the UK",
    );
    runs::reach(&mut run, 2);
    runs::tallies(&mut run, &[("pages read", 9)]);
    pictures("comparison-check", &run, (74, 48), true);
}

#[test]
fn test_picture_card_question() {
    let mut run = runs::begun(ResearchKind::Report, "rust", "rust");
    runs::reach(&mut run, 0);
    runs::ask(&mut run, "Which part of rust?");
    pictures("report-question", &run, (12, 10), false);
}

#[test]
fn test_picture_card_tracker_and_report_running() {
    pictures("tracker-running", &runs::tracker(), (125, 1), false);
    pictures("report-running", &runs::report(), (65, 1), false);
}

#[test]
fn test_picture_card_finished() {
    pictures(
        "comparison-finished",
        &runs::finished_comparison(),
        (400, 1),
        false,
    );
    let news = "4 added, 2 changed, 1 removed, 3 not confirmed";
    let run = runs::finished(runs::tracker(), news, Some("UPDATE-2026-12-24.md"));
    pictures("tracker-finished", &run, (300, 1), false);
    pictures(
        "report-finished",
        &runs::finished_report(20, 145),
        (500, 1),
        false,
    );
}

/// A comparison that starts from its saved list, which held too many.
#[test]
fn test_picture_card_skipped_steps_and_a_cut_list() {
    let topic = "compare the small SUVs on the market in the UK";
    let mut run = runs::begun(ResearchKind::Compare, "small-suvs-uk", topic);
    for step in 0..3 {
        runs::skip(&mut run, step, "the saved list is used");
    }
    runs::reach_from(&mut run, 3, 3);
    runs::now_doing(&mut run, "reading cars.example", false);
    pictures("comparison-skipped", &run, (20, 1), false);
    runs::note(
        &mut run,
        "A comparison holds 12 alternatives, so these were left out: Example Motors Estate, \
         Example Motors Coupe, Example Motors City.",
    );
    pictures("comparison-cut", &run, (24, 1), false);
}

#[test]
fn test_picture_card_stopped_and_failed() {
    let run = runs::stopped(runs::comparison());
    pictures("comparison-stopped", &run, (200, 1), false);
    let run = runs::stopped(runs::report());
    pictures("report-stopped", &run, (90, 1), false);
    let run = runs::stopped(runs::tracker());
    pictures("tracker-stopped", &run, (90, 1), false);
    let run = runs::without_pages();
    pictures("comparison-failed", &run, (200, 1), false);
}

#[test]
fn test_picture_card_twelve_rows() {
    let mut run = runs::twelve();
    pictures("comparison-twelve", &run, (640, 1), false);
    runs::skip(&mut run, 1, "you named them");
    runs::note(
        &mut run,
        "You named 14 alternatives; the first 12 were used.",
    );
    pictures("comparison-twelve-notes", &run, (640, 1), false);
}

#[test]
fn test_picture_chip() {
    for (state, waits) in [("step", false), ("check", true)] {
        for (size, theme, suffix) in [
            (NORMAL, Theme::Dark, ""),
            (NORMAL, Theme::Light, ""),
            (SMALLEST, Theme::Dark, "-small"),
        ] {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let mut app = {
                let _enter = runtime.enter();
                support::make_app()
            };
            let run = runs::comparison();
            if waits {
                app.research_reviews.push(review(&run, 252));
            }
            app.research_progress.push(run);
            let draw = move |ui: &mut egui::Ui, palette: &codemason_gui::palette::Palette| {
                egui::Frame::new().inner_margin(16.0).show(ui, |ui| {
                    status_bar_ui(ui, &mut app, palette);
                });
            };
            let name = format!("chip-{state}{suffix}");
            let path = picture(TASK, &name, size, theme, draw, |_| {});
            assert!(path.is_file(), "{}", path.display());
        }
    }
}

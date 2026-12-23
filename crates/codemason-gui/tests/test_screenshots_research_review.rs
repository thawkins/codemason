//! Pictures of the screen that checks the list of a comparison or tracker, for
//! a person to review. See `screenshots.rs` for how they are made and where
//! they go. Every name and number is made up.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{
    Alternative, Better, MAX_ALTERNATIVES, Property, RecipePlan, ResearchKind,
};
use codemason_app_core::research_progress::ResearchProgress;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::dialogs::research_review::{
    ADD_ALTERNATIVE, NEW_ALTERNATIVE, add_seen_label, open, show_at,
};
use codemason_gui::material::editable::remove_label;
use codemason_gui::panels::research_widget::run_ui;
use egui::{Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

fn found(name: &str, sites: usize) -> Alternative {
    Alternative {
        name: name.to_string(),
        sites,
        yours: false,
        named_by: vec!["cars.example".to_string(), "drive.example".to_string()],
    }
}

fn property(name: &str, better: Better, weight: u8) -> Property {
    Property {
        better,
        weight,
        ..Property::named(name)
    }
}

fn comparison() -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: "best-selling small SUVs in the UK, 2026".to_string(),
        alternatives: vec![
            found("Ford Puma", 6),
            found("Nissan Juke", 5),
            found("Volkswagen T-Roc", 4),
            found("Kia Stonic", 3),
            found("Peugeot 2008", 1),
        ],
        also_seen: vec![
            found("Seat Arona", 2),
            found("Skoda Kamiq", 2),
            found("Renault Captur", 1),
        ],
        item_kind: String::new(),
        properties: vec![
            property("Price from", Better::Lower, 5),
            property("Boot space", Better::Higher, 3),
            property("Running cost", Better::Lower, 4),
            property("Safety rating", Better::Higher, 4),
            property("Warranty", Better::Higher, 2),
            property("Comfort", Better::Judgement, 3),
        ],
    }
}

fn tracker() -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Track,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: "model release".to_string(),
        properties: ["Version", "Price", "Context length"]
            .map(Property::named)
            .to_vec(),
    }
}

fn review(plan: RecipePlan) -> PendingReview {
    let (name, topic) = match plan.kind {
        ResearchKind::Track => ("ai-models", "new AI models"),
        ResearchKind::Compare | ResearchKind::Report => {
            ("small-suvs", "compare the top 5 small SUVs in the UK")
        }
    };
    PendingReview {
        name: name.to_string(),
        topic: topic.to_string(),
        plan,
        deadline: None,
        session_id: Some("s".to_string()),
    }
}

/// An App for a picture, in `theme`.
fn app(theme: Theme) -> App {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let _enter = runtime.enter();
    let mut app = support::make_app();
    app.session.session_id = Some("s".to_string());
    let name = match theme {
        Theme::Light => "document-light",
        Theme::Dark => "document-dark",
    };
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named(name.to_string());
    app
}

/// Picture `plan` as `state` after `steps`, in every theme at the normal size
/// and in the dark one at the smallest.
fn pictures(state: &str, plan: &RecipePlan, steps: impl Fn(&mut Harness<'static>)) {
    for (size, theme, suffix) in [
        (NORMAL, Theme::Dark, ""),
        (NORMAL, Theme::Light, ""),
        (SMALLEST, Theme::Dark, "-small"),
    ] {
        let mut app = app(theme);
        let now = Instant::now();
        let mut review = review(plan.clone());
        review.deadline = Some(now + Duration::from_secs(272));
        let item = review.name.clone();
        app.research_reviews.push(review);
        let mut opened = false;
        let draw = move |ui: &mut egui::Ui, _: &codemason_gui::palette::Palette| {
            if !opened {
                opened = true;
                open(ui.ctx(), &item);
            }
            show_at(ui.ctx(), &mut app, now);
        };
        let name = format!("review-{state}{suffix}");
        let path = picture(15, &name, size, theme, draw, |harness| {
            harness.run_steps(4);
            steps(harness);
        });
        assert!(path.is_file(), "{}", path.display());
    }
}

fn click(harness: &mut Harness<'static>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
    harness.get_by_label(label).click();
    harness.run();
}

/// Type `name` into the field for another alternative and press Enter.
fn add(harness: &mut Harness<'static>, name: &str) {
    if harness.query_by_label(NEW_ALTERNATIVE).is_none() {
        click(harness, ADD_ALTERNATIVE);
    }
    harness.get_by_label(NEW_ALTERNATIVE).type_text(name);
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
}

#[test]
fn test_picture_review_comparison() {
    pictures("comparison", &comparison(), |_| {});
}

#[test]
fn test_picture_review_edited() {
    pictures("edited", &comparison(), |harness| {
        click(harness, &remove_label("Peugeot 2008"));
        add(harness, "MG ZS");
    });
}

#[test]
fn test_picture_review_empty() {
    let mut plan = comparison();
    plan.also_seen.clear();
    plan.alternatives.truncate(1);
    pictures("empty", &plan, |harness| {
        click(harness, &remove_label("Ford Puma"));
    });
}

#[test]
fn test_picture_review_full() {
    let mut plan = comparison();
    for n in plan.alternatives.len()..MAX_ALTERNATIVES {
        let name = format!("Example Crossover {n} with a rather long name for its special edition");
        plan.alternatives.push(found(&name, 2));
    }
    pictures("full", &plan, |harness| {
        click(harness, &add_seen_label("Seat Arona"));
    });
}

#[test]
fn test_picture_review_tracker() {
    pictures("tracker", &tracker(), |_| {});
}

/// The run's card while its list waits and the screen is hidden.
#[test]
fn test_picture_review_card() {
    for theme in Theme::ALL {
        let mut waiting = review(comparison());
        waiting.deadline = Some(Instant::now() + Duration::from_secs(272));
        let run =
            ResearchProgress::new("small-suvs", &waiting.topic).with_kind(ResearchKind::Compare);
        let mut markdown = egui_commonmark::CommonMarkCache::default();
        let draw = move |ui: &mut egui::Ui, palette: &codemason_gui::palette::Palette| {
            egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
                let root = Path::new(".");
                run_ui(ui, palette, &run, Some(&waiting), &mut markdown, root);
            });
        };
        let size = Vec2::new(800.0, 260.0);
        let path = picture(15, "review-card", size, theme, draw, |_| {});
        assert!(path.is_file(), "{}", path.display());
    }
}

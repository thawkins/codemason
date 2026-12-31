//! Tests for `codemason_gui::material::feedback` and the shared material
//! helpers: the slider follows clicks and arrow keys and stays in range, the
//! progress indicator's size, the snackbar's action, the tooltip card's
//! heading, state and facts, and elevation shadows.

#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::agent_rows::{RowTip, TipField, TipTone};
use codemason_gui::material::elevation_shadow;
use codemason_gui::material::feedback::{
    CIRCULAR_SIZE, STACKED_TRACK_HEIGHT, SWATCH_SIZE, TRACK_HEIGHT, card_tooltip,
    circular_progress, circular_progress_sized, linear_progress, slider, snackbar, snackbar_at_top,
    snackbar_with_actions, stacked_progress, swatch,
};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

#[test]
fn test_material_feedback_slider_follows_click_and_keys_within_range() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 80.0))
        .build_ui_state(
            move |ui, value: &mut f32| {
                slider(ui, &palette, value, 0.0..=100.0, "Zoom");
            },
            0.0,
        );
    // A click in the middle of the track moves the value to the middle.
    harness.get_by_label("Zoom").click();
    harness.run();
    let middle = *harness.state();
    assert!((middle - 50.0).abs() < 2.0, "{middle}");
    harness.get_by_label("Zoom").focus();
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert!((*harness.state() - (middle + 1.0)).abs() < 0.01);
    for _ in 0..200 {
        harness.key_press(egui::Key::ArrowLeft);
    }
    harness.run();
    assert!(harness.state().abs() < f32::EPSILON);
}

#[test]
fn test_material_feedback_linear_progress_is_a_thin_track() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 40.0))
        .build_ui(move |ui| {
            let response = linear_progress(ui, &palette, Some(0.5));
            assert!((response.rect.height() - TRACK_HEIGHT).abs() < 0.5);
        });
    drop(harness);
}

#[test]
fn test_material_feedback_circular_progress_is_a_labelled_square() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(120.0, 120.0))
        .build_ui(move |ui| {
            let response = circular_progress(ui, &palette, "Loading models");
            assert!((response.rect.width() - CIRCULAR_SIZE).abs() < 0.5);
            assert!((response.rect.height() - CIRCULAR_SIZE).abs() < 0.5);
        });
    harness.get_by_role_and_label(Role::ProgressIndicator, "Loading models");
}

#[test]
fn test_material_feedback_circular_progress_asks_for_the_next_frame_rather_than_spinning() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(120.0, 120.0))
        .build_ui(move |ui| {
            circular_progress(ui, &palette, "Loading models");
        });
    // `run` settles once a frame stops asking for an immediate repaint, so
    // reaching its end at all proves the spinner does not spin at full rate.
    harness.run();
    let delay = harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert_eq!(delay, std::time::Duration::from_millis(33));
}

#[test]
fn test_material_feedback_small_circular_progress_keeps_its_size_and_slower_frame() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(120.0, 120.0))
        .build_ui(move |ui| {
            let response = circular_progress_sized(ui, &palette, 14.0, "Working");
            assert!((response.rect.width() - 14.0).abs() < 0.5);
            assert!((response.rect.height() - 14.0).abs() < 0.5);
        });
    harness.run();
    harness.get_by_role_and_label(Role::ProgressIndicator, "Working");
    // A text-height spinner wakes the window every 60 ms, not every 33 ms.
    let delay = harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert_eq!(delay, std::time::Duration::from_millis(60));
}

#[test]
fn test_material_feedback_stacked_progress_is_labelled_and_fills_the_width() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 40.0))
        .build_ui(move |ui| {
            let width = ui.available_width();
            let segments = [
                (0.25, egui::Color32::RED),
                (0.0005, egui::Color32::GREEN),
                (2.0, egui::Color32::BLUE),
            ];
            let response = stacked_progress(ui, &palette, &segments, "31% used");
            assert!((response.rect.height() - STACKED_TRACK_HEIGHT).abs() < 0.5);
            assert!((response.rect.width() - width).abs() < 0.5);
            let square = swatch(ui, egui::Color32::RED);
            assert!((square.rect.width() - SWATCH_SIZE).abs() < 0.5);
        });
    harness.get_by_label("31% used");
}

#[test]
fn test_material_feedback_snackbar_reports_its_action() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .build_ui_state(
            move |ui, undone: &mut bool| {
                let id = egui::Id::unique("test_snackbar");
                let clicked = snackbar(ui.ctx(), &palette, id, "Saved", "Note saved", Some("Undo"));
                if clicked {
                    *undone = true;
                }
            },
            false,
        );
    // The message is a labelled status under the snackbar's own name, so a
    // caller that showed the same notice twice would still find each one.
    harness.get_by_role_and_label(Role::Status, "Saved");
    harness.get_by_label("Note saved");
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(*harness.state());
}

#[test]
fn test_material_feedback_snackbar_at_top_hangs_from_its_edge() {
    let palette = support_material::palette();
    let size = egui::vec2(400.0, 300.0);
    let mut harness = support_material::builder().with_size(size).build_ui_state(
        move |ui, undone: &mut bool| {
            let ctx = ui.ctx();
            let id = egui::Id::unique("test_snackbar_at_top");
            if snackbar_at_top(ctx, &palette, id, "Top", "At the top", Some("Undo"), 40.0) {
                *undone = true;
            }
            let id = egui::Id::unique("test_snackbar");
            snackbar(ctx, &palette, id, "Bottom", "At the bottom", Some("Redo"));
        },
        false,
    );
    let top = harness.get_by_role_and_label(Role::Status, "Top").rect();
    assert!((top.top() - 40.0).abs() < 0.5, "{top}");
    assert!((top.center().x - size.x / 2.0).abs() < 1.0, "{top}");
    let bottom = harness.get_by_role_and_label(Role::Status, "Bottom").rect();
    assert!(bottom.top() > size.y / 2.0, "{bottom}");
    // One look: the same height for one line and an action.
    assert!(
        (top.height() - bottom.height()).abs() < 0.5,
        "{top} {bottom}"
    );
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(*harness.state());
}

#[test]
fn test_material_feedback_snackbar_with_actions_wraps_and_says_which_was_pressed() {
    let palette = support_material::palette();
    let size = egui::vec2(400.0, 300.0);
    let text = format!("Saved in /{}", "folder".repeat(30));
    let shown = text.clone();
    let mut harness = support_material::builder().with_size(size).build_ui_state(
        move |ui, pressed: &mut Vec<usize>| {
            let id = egui::Id::unique("test_snackbar");
            let actions = ["Open", "Dismiss"];
            let bar = snackbar_with_actions(
                ui.ctx(),
                &palette,
                id,
                "Saved",
                &shown,
                200.0,
                (&actions, true),
            );
            pressed.extend(bar.iter().position(egui::Response::clicked));
        },
        Vec::new(),
    );
    let bar = harness.get_by_role_and_label(Role::Status, "Saved").rect();
    assert!(bar.left() >= 0.0 && bar.right() <= size.x, "{bar}");
    assert!((bar.bottom() - 200.0).abs() < 0.5, "{bar}");
    let line = harness.get_by_label(&text).rect();
    assert!(bar.contains_rect(line), "{line} in {bar}");
    for name in ["Dismiss", "Open"] {
        let button = harness.get_by_role_and_label(Role::Button, name);
        assert!(bar.contains_rect(button.rect()), "{name}");
        assert!(button.rect().top() >= line.bottom(), "{name}");
        button.click();
        harness.run();
    }
    assert_eq!(*harness.state(), [1, 0]);
}

#[test]
fn test_material_feedback_elevation_shadows_grow_with_level() {
    let palette = support_material::palette();
    assert_eq!(elevation_shadow(0, &palette), egui::Shadow::NONE);
    let blurs: Vec<u8> = (1..=3)
        .map(|level| elevation_shadow(level, &palette).blur)
        .collect();
    assert!(blurs.windows(2).all(|pair| pair[0] < pair[1]), "{blurs:?}");
}

#[test]
fn test_material_feedback_card_tooltip_shows_heading_state_and_facts() {
    let palette = support_material::palette();
    let tip = RowTip {
        heading: "Session Write the parser".to_string(),
        state: "waiting for you".to_string(),
        tone: TipTone::Waiting,
        fields: vec![
            TipField::new("Agent", "general"),
            TipField::new("Backend", "Docker container"),
        ],
        hint: Some("Open to watch it and message it".to_string()),
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .build_ui(move |ui| {
            card_tooltip(ui.ctx(), &tip, egui::pos2(10.0, 10.0), &palette);
        });
    // Each part is its own label, so a screen reader reads the heading, what
    // the row is doing, one row per fact and the hint - not one run-on line.
    harness.get_by_label("Session Write the parser");
    harness.get_by_label("waiting for you");
    harness.get_by_label("Agent");
    harness.get_by_label("general");
    harness.get_by_label("Backend");
    harness.get_by_label("Docker container");
    harness.get_by_label("Open to watch it and message it");
}

#[test]
fn test_material_feedback_card_tooltip_waits_for_the_pointer_to_rest() {
    // egui holds its own tooltips back until the pointer has rested for
    // `tooltip_delay`; a card drawn the instant a widget is hovered flashed off
    // every row as the pointer swept down a pane. Crossing a row shows
    // nothing, resting on it shows the card, and the wait schedules the frame
    // that draws it.
    let palette = support_material::palette();
    let tip = RowTip {
        heading: "Session a".to_string(),
        state: "running".to_string(),
        tone: TipTone::Active,
        fields: Vec::new(),
        hint: None,
    };
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .build_ui(move |ui| {
            let (row, response) =
                ui.allocate_exact_size(egui::vec2(600.0, 40.0), egui::Sense::hover());
            if response.hovered() {
                card_tooltip(ui.ctx(), &tip, row.left_top(), &palette);
            }
        });
    let inside = egui::pos2(300.0, 20.0);
    harness.hover_at(inside);
    // The frame the pointer arrives on and the one after it: the pointer is
    // still travelling and the delay has not run, so nothing is drawn.
    for _ in 0..2 {
        harness.step();
        assert!(
            harness.query_by_label("Session a").is_none(),
            "a card shown before the pointer rested"
        );
    }
    // The card schedules the frame that draws it, so a still pointer that
    // generates no input still sees it.
    harness.run_steps(8);
    harness.get_by_label("Session a");
}

#[test]
fn test_material_feedback_card_tooltip_opens_where_it_is_anchored() {
    let palette = support_material::palette();
    let tip = RowTip {
        heading: "Session a".to_string(),
        state: "running".to_string(),
        tone: TipTone::Active,
        fields: Vec::new(),
        hint: None,
    };
    let anchor = egui::pos2(200.0, 120.0);
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .build_ui(move |ui| {
            card_tooltip(ui.ctx(), &tip, anchor, &palette);
        });
    // The card starts at the anchor it was given, not at the corner of a
    // widget: a row filling a pane would otherwise open its tooltip at the
    // pane's own left edge. The heading sits inside the card's padding.
    let heading = harness.get_by_label("Session a").rect();
    let (pad_x, pad_y) = (
        codemason_gui::material::feedback::CARD_MARGIN_X,
        codemason_gui::material::feedback::CARD_MARGIN_Y,
    );
    assert!(
        (heading.left() - (anchor.x + pad_x)).abs() < 2.0
            && (heading.top() - (anchor.y + pad_y)).abs() < 2.0,
        "the card starts at {anchor:?} and insets its heading by {pad_x}/{pad_y}: {heading:?}"
    );
}

#[test]
fn test_material_feedback_card_tooltip_wraps_a_long_fact_value() {
    // A card's text can run on past its width - a session title, a branch name,
    // a model id, a hint. A grid cell lays its text out with `Extend`, so such
    // a value widened the card instead of wrapping. Anything over forty
    // characters wraps onto the card's own width; a short value stays on its
    // line.
    let palette = support_material::palette();
    let long_heading = "Session a title that runs well past forty characters long";
    let long_value = "feature/a-branch-name-that-runs-well-past-forty-characters-long";
    let long_hint = "Open it to watch the run and send it another message here";
    for text in [long_heading, long_value, long_hint] {
        assert!(text.chars().count() > 40, "{text}");
    }
    let tip = RowTip {
        heading: long_heading.to_string(),
        state: "running".to_string(),
        tone: TipTone::Active,
        fields: vec![
            TipField::new("Branch", long_value),
            TipField::new("Agent", "general"),
        ],
        hint: Some(long_hint.to_string()),
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(700.0, 400.0))
        .build_ui(move |ui| {
            card_tooltip(ui.ctx(), &tip, egui::pos2(10.0, 10.0), &palette);
        });
    let one_line = harness.get_by_label("general").rect();
    // The card opens at x = 10 and holds the tooltip's own width; nothing in it
    // runs past that.
    let card_right = 10.0 + 500.0;
    for text in [long_heading, long_value, long_hint] {
        let line = harness.get_by_label(text).rect();
        assert!(
            line.height() > one_line.height() * 1.5,
            "a {}-character line should wrap onto more than one: {line:?} against {one_line:?}",
            text.chars().count()
        );
        assert!(
            line.right() <= card_right,
            "the wrapped line stays inside the card: {line:?}"
        );
    }
    // A short value keeps its single line.
    assert!(
        (one_line.height() - harness.get_by_label("Branch").rect().height()).abs() < 0.5,
        "a short line keeps its single line"
    );
}

#[test]
fn test_material_feedback_card_tooltip_wraps_to_a_narrow_width() {
    let palette = support_material::palette();
    let heading = "A narrow card needs this heading";
    let value = "A branch name wider than its cell";
    let tip = RowTip {
        heading: heading.to_string(),
        state: "waiting for operator".to_string(),
        tone: TipTone::Waiting,
        fields: vec![TipField::new("Long field label", value)],
        hint: None,
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(200.0, 300.0))
        .with_context_setup(|ctx| {
            ctx.all_styles_mut(|style| style.spacing.tooltip_width = 120.0);
        })
        .build_ui(move |ui| {
            card_tooltip(ui.ctx(), &tip, egui::pos2(10.0, 10.0), &palette);
        });
    let card_right = 10.0 + 120.0;
    for text in [heading, "Long field label", value] {
        let line = harness.get_by_label(text).rect();
        assert!(
            line.height() > 15.0,
            "text should wrap within the narrow card: {text:?} {line:?}"
        );
        assert!(
            line.right() <= card_right,
            "text stays inside the narrow card: {text:?} {line:?}"
        );
    }
}

#[test]
fn test_material_feedback_card_tooltip_says_only_what_it_has() {
    let palette = support_material::palette();
    let tip = RowTip {
        heading: "Shell".to_string(),
        state: "done".to_string(),
        tone: TipTone::Resting,
        fields: Vec::new(),
        hint: None,
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .build_ui(move |ui| {
            card_tooltip(ui.ctx(), &tip, egui::pos2(10.0, 10.0), &palette);
        });
    // A tip with no facts is just its heading and state: no empty grid, and
    // no filler row standing in for a fact it does not have.
    harness.get_by_label("Shell");
    harness.get_by_label("done");
}

/// R-31: an error banner announces the whole error as an alert and draws the
/// actions it is given beneath it.
#[test]
fn test_material_error_banner_states_the_error_and_its_actions() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .build_ui(move |ui| {
            codemason_gui::material::feedback::error_banner(
                ui,
                &palette,
                "the provider refused the request because the key has expired",
                |ui| {
                    let _ = ui.button("Retry");
                },
            );
        });
    harness.get_by_role_and_label(
        Role::Alert,
        "the provider refused the request because the key has expired",
    );
    harness.get_by_label("Retry");
}

/// A notice is as wide as its text needs, and stays inside a narrow pane.
#[test]
fn test_material_notice_fits_its_text_and_its_pane() {
    let drawn = |width: f32| {
        let palette = support_material::palette();
        let place = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let seen = std::rc::Rc::clone(&place);
        let harness = support_material::builder()
            .with_size(egui::vec2(width, 100.0))
            .build_ui(move |ui| {
                let icon = codemason_gui::icons::Icon::Info;
                let text = "DRY RUN - nothing is started";
                let notice = codemason_gui::material::feedback::notice(ui, &palette, icon, text);
                seen.set(notice.rect);
            });
        let text = harness.get_by_role_and_label(Role::Label, "DRY RUN - nothing is started");
        assert!(place.get().contains_rect(text.rect()), "at {width}");
        place.get()
    };
    assert!(drawn(800.0).width() < 400.0);
    assert!(drawn(120.0).right() <= 120.0);
}

/// A banner without actions ends with its text: no empty row is left for them.
#[test]
fn test_material_error_banner_without_actions_is_only_its_text() {
    let height = |action: bool| {
        let palette = support_material::palette();
        let harness = support_material::builder()
            .with_size(egui::vec2(300.0, 200.0))
            .build_ui(move |ui| {
                codemason_gui::material::feedback::error_banner(ui, &palette, "refused", |ui| {
                    if action {
                        let _ = ui.button("Retry");
                    }
                });
            });
        let banner = harness.get_by_role_and_label(Role::Alert, "refused").rect();
        let text = harness.get_by_role_and_label(Role::Label, "refused").rect();
        (text.top() - banner.top(), banner.bottom() - text.bottom())
    };
    let (above, below) = height(false);
    assert!((above - below).abs() < 1.0, "{above} above, {below} below");
    let (above, below) = height(true);
    assert!(below > above + 15.0, "the action has its row: {below}");
}

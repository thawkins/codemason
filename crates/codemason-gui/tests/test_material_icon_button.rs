//! Tests for `codemason_gui::material::icon_button`: size, click reporting
//! and the toggle state exposed to accessibility.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::icons::Icon;
use codemason_gui::material::icon_button::{
    DENSE_SIZE, IconButtonKind, PaintedIcon, SIZE, icon_button, icon_button_dense,
    painted_icon_button, painted_icon_shapes,
};
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn test_material_icon_button_is_a_40_point_square() {
    let palette = support_material::palette();
    for kind in [IconButtonKind::Standard, IconButtonKind::Filled] {
        let harness = support_material::builder().build_ui(move |ui| {
            icon_button(ui, &palette, kind, Icon::Copy, "Copy", None);
        });
        let rect = harness.get_by_label("Copy").rect();
        assert!((rect.width() - SIZE).abs() < 0.5, "{kind:?}");
        assert!((rect.height() - SIZE).abs() < 0.5, "{kind:?}");
    }
}

#[test]
fn test_material_icon_button_toggle_flips_on_click_and_reports_state() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, on: &mut bool| {
            let response = icon_button(
                ui,
                &palette,
                IconButtonKind::Filled,
                Icon::Info,
                "Details",
                Some(*on),
            );
            if response.clicked() {
                *on = !*on;
            }
        },
        false,
    );
    assert_eq!(
        harness.get_by_label("Details").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::False)
    );
    harness.get_by_label("Details").click();
    harness.run();
    assert!(*harness.state());
    assert_eq!(
        harness.get_by_label("Details").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
}

#[test]
fn test_material_dense_icon_button_is_one_text_row() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        icon_button_dense(
            ui,
            &palette,
            IconButtonKind::Standard,
            Icon::UnfoldLess,
            "Collapse all",
            None,
        );
    });
    let rect = harness.get_by_label("Collapse all").rect();
    assert!((rect.width() - DENSE_SIZE).abs() < 0.5, "{}", rect.width());
    assert!(
        (rect.height() - DENSE_SIZE).abs() < 0.5,
        "{}",
        rect.height()
    );
    // Dense is smaller than the standard target, so a text row does not grow.
    let dense_is_smaller = DENSE_SIZE < SIZE;
    assert!(dense_is_smaller, "dense {DENSE_SIZE} vs standard {SIZE}");
}

#[test]
fn test_material_painted_icons_stay_inside_their_square() {
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(16.0, 16.0));
    for icon in PaintedIcon::ALL {
        let shapes = painted_icon_shapes(rect, icon, egui::Color32::WHITE);
        assert!(!shapes.is_empty(), "{icon:?} paints something");
        for shape in &shapes {
            assert!(
                rect.expand(1.0).contains_rect(shape.visual_bounding_rect()),
                "{icon:?} stays in its square"
            );
        }
    }
    // Pause is two bars; Play one filled triangle.
    assert_eq!(
        painted_icon_shapes(rect, PaintedIcon::Pause, egui::Color32::WHITE).len(),
        2
    );
    assert_eq!(
        painted_icon_shapes(rect, PaintedIcon::Play, egui::Color32::WHITE).len(),
        1
    );
}

/// The clock a scheduled run's session row draws: a ring and two hands, all
/// inside the row's square, and nothing for a session the user started.
#[test]
fn test_material_schedule_icon_is_a_clock_face() {
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(16.0, 16.0));
    let shapes = painted_icon_shapes(rect, PaintedIcon::Schedule, egui::Color32::WHITE);
    assert_eq!(shapes.len(), 3, "the ring and the two hands");
    for shape in &shapes {
        assert!(
            rect.expand(1.0).contains_rect(shape.visual_bounding_rect()),
            "the clock stays in its square"
        );
    }
    assert_eq!(
        codemason_gui::panels::sessions::session_clock(true),
        Some(PaintedIcon::Schedule),
        "a session a schedule started is marked with the clock"
    );
    assert_eq!(
        codemason_gui::panels::sessions::session_clock(false),
        None,
        "a session the user started carries no mark"
    );
}

#[test]
fn test_material_painted_icon_button_clicks_only_when_enabled() {
    let palette = support_material::palette();
    for enabled in [true, false] {
        let mut harness = support_material::builder().build_ui_state(
            move |ui, clicks: &mut u32| {
                let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(20.0, 20.0));
                ui.allocate_rect(rect, egui::Sense::hover());
                let response = painted_icon_button(
                    ui,
                    egui::Id::unique("trash"),
                    rect,
                    &palette,
                    PaintedIcon::Trash,
                    "Delete",
                    enabled,
                );
                if response.clicked() {
                    *clicks += 1;
                }
            },
            0,
        );
        assert_eq!(
            harness
                .get_by_label("Delete")
                .accesskit_node()
                .is_disabled(),
            !enabled
        );
        harness.get_by_label("Delete").click();
        harness.run();
        assert_eq!(*harness.state(), u32::from(enabled), "enabled: {enabled}");
    }
}

#[test]
fn test_material_painted_refresh_icon_turns_inside_its_square() {
    use codemason_gui::material::icon_button::refresh_icon_shapes;
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(16.0, 16.0));
    let bounds = |angle: f32| {
        let shapes = refresh_icon_shapes(rect, egui::Color32::WHITE, angle);
        assert_ne!(shapes.len(), 0);
        let mut all = egui::Rect::NOTHING;
        for shape in &shapes {
            let b = shape.visual_bounding_rect();
            assert!(rect.expand(1.0).contains_rect(b), "stays in its square");
            all = all.union(b);
        }
        all
    };
    let still = bounds(0.0);
    let turned = bounds(std::f32::consts::FRAC_PI_2);
    assert_ne!(still, turned, "the arrow turns with the angle");
    assert_eq!(
        still,
        bounds(std::f32::consts::TAU),
        "a full turn comes back"
    );
}

#[test]
fn test_material_activity_indicator_is_labelled_and_inert() {
    use codemason_gui::material::icon_button::{Activity, activity_indicator};
    let palette = support_material::palette();
    for (activity, label) in [
        (Activity::Active, "Active"),
        (Activity::Idle, "Idle"),
        (Activity::Inert, "Idle"),
    ] {
        let harness = support_material::builder().build_ui(move |ui| {
            let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(20.0, 20.0));
            ui.allocate_rect(rect, egui::Sense::hover());
            activity_indicator(
                ui,
                egui::Id::unique("activity"),
                rect,
                &palette,
                activity,
                0.3,
            );
        });
        harness.get_by_label(label);
    }
}

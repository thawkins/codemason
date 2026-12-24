//! Tests for `codemason_gui::material::checkbox`: size, state and clicks.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::DISABLED_CONTENT_OPACITY;
use codemason_gui::material::checkbox::{
    HEIGHT, TWO_LINE_HEIGHT, checkbox, checkbox_box, checkbox_row,
};
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn test_material_checkbox_toggles_and_reports_state() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, checked: &mut bool| {
            if checkbox(ui, &palette, *checked, "Remove this item").clicked() {
                *checked = !*checked;
            }
        },
        false,
    );
    let rect = harness.get_by_label("Remove this item").rect();
    assert!((rect.height() - HEIGHT).abs() < 0.5, "{rect:?}");
    assert_eq!(
        harness
            .get_by_label("Remove this item")
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::False)
    );
    harness.get_by_label("Remove this item").click();
    harness.run();
    assert!(*harness.state());
    assert_eq!(
        harness
            .get_by_label("Remove this item")
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::True)
    );
}

#[test]
fn test_material_checkbox_row_is_two_lines_and_carries_its_path() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, checked: &mut bool| {
            if checkbox_row(
                ui,
                &palette,
                *checked,
                "app / feature",
                "/tmp/trees/app-feature",
            )
            .clicked()
            {
                *checked = !*checked;
            }
        },
        false,
    );
    let rect = harness.get_by_label("app / feature").rect();
    assert!((rect.height() - TWO_LINE_HEIGHT).abs() < 0.5, "{rect:?}");
    let node = harness.get_by_label("app / feature").accesskit_node();
    assert_eq!(
        node.description().as_deref(),
        Some("/tmp/trees/app-feature"),
        "the second line is the control's description"
    );
    harness.get_by_label("app / feature").click();
    harness.run();
    assert!(*harness.state());
}

#[test]
fn test_material_checkbox_grows_to_hold_a_wrapped_label() {
    // A narrow window makes this label wrap. The row must grow with it: a fixed
    // height would draw the wrapped lines past the row and over the next entry,
    // which is what makes it unclear which checkbox removes which folder.
    let palette = support_material::palette();
    let label = "app / a-very-long-branch-name-that-cannot-fit-one-line";
    let mut harness = support_material::builder()
        .with_size(egui::vec2(220.0, 400.0))
        .build_ui_state(
            move |ui, checked: &mut bool| {
                if checkbox_row(ui, &palette, *checked, label, "/trees/app-long-branch").clicked() {
                    *checked = !*checked;
                }
            },
            false,
        );
    let rect = harness.get_by_label(label).rect();
    assert!(
        rect.height() > TWO_LINE_HEIGHT + 0.5,
        "a wrapped label grows the row past the one-line minimum: {rect:?}"
    );

    // The wrapped text stays inside the row it belongs to, so it cannot cover a
    // neighbouring entry.
    harness.run();
    let response_rect = harness.get_by_label(label).rect();
    assert!(response_rect.height() > TWO_LINE_HEIGHT + 0.5, "{rect:?}");
}

#[test]
fn test_material_checkbox_box_is_a_named_square_that_toggles() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, checked: &mut bool| {
            if checkbox_box(ui, &palette, *checked, "Select this row").clicked() {
                *checked = !*checked;
            }
            ui.add_enabled_ui(false, |ui| {
                checkbox_box(ui, &palette, false, "Not this one");
            });
        },
        false,
    );
    let node = harness.get_by_label("Select this row");
    assert_eq!(node.rect().size(), egui::Vec2::splat(HEIGHT));
    let state = node.accesskit_node().toggled();
    assert_eq!(state, Some(egui::accesskit::Toggled::False));
    node.click();
    harness.run();
    assert!(*harness.state());
    let state = harness.get_by_label("Select this row").accesskit_node();
    assert_eq!(state.toggled(), Some(egui::accesskit::Toggled::True));
    // Its name is not drawn, and a disabled one says so.
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Label, "Select this row")
            .is_none()
    );
    let disabled = harness.get_by_label("Not this one").accesskit_node();
    assert!(disabled.is_disabled());
}

/// A ticked box that cannot be changed must not look like one that can.
#[test]
fn test_material_checkbox_ticked_and_disabled_has_the_disabled_colour() {
    use codemason_gui::palette::rgb;
    let palette = support_material::palette();
    let primary = rgb(palette.m3.primary);
    let disabled = rgb(palette.m3.on_surface).gamma_multiply(DISABLED_CONTENT_OPACITY);
    for enabled in [true, false] {
        for alone in [true, false] {
            let mut harness = support_material::builder().build_ui(move |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    if alone {
                        checkbox_box(ui, &palette, true, "Tick");
                    } else {
                        checkbox(ui, &palette, true, "Tick");
                    }
                });
            });
            harness.run();
            // egui fades everything in a disabled ui as well.
            let fade = harness.ctx.global_style().visuals.disabled_alpha();
            let (expected, wrong) = if enabled {
                (primary, disabled)
            } else {
                (disabled.gamma_multiply(fade), primary.gamma_multiply(fade))
            };
            let fills: Vec<_> = harness
                .output()
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => Some(rect.fill),
                    _ => None,
                })
                .collect();
            let why = format!("enabled {enabled}, alone {alone}: {fills:?}");
            assert!(fills.contains(&expected), "{why}");
            assert!(!fills.contains(&wrong), "{why}");
        }
    }
}

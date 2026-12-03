//! Tests for `codemason_gui::material::checkbox`: size, state and clicks.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::checkbox::{HEIGHT, TWO_LINE_HEIGHT, checkbox, checkbox_row};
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

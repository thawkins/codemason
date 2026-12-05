//! Tests for `codemason_gui::material::dialog`: the dialog surface, and the
//! action row's height and right-to-left order.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::button::{ButtonKind, HEIGHT, button};
use codemason_gui::material::dialog::{
    dialog_actions, dialog_body, dialog_error, dialog_frame, dialog_headline,
};
use codemason_gui::metrics::radius;
use codemason_gui::palette::rgb;
use egui_kittest::kittest::Queryable;

#[test]
fn test_material_dialog_frame_is_extra_large_and_raised() {
    let palette = support_material::palette();
    let frame = dialog_frame(&palette);
    assert_eq!(frame.fill, rgb(palette.m3.surface_container_high));
    assert_eq!(frame.corner_radius, egui::CornerRadius::same(radius::XL));
    assert_ne!(frame.shadow, egui::Shadow::NONE);
}

#[test]
fn test_material_dialog_actions_are_one_row_with_the_first_rightmost() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(480.0, 400.0))
        .build_ui(move |ui| {
            dialog_frame(&palette).show(ui, |ui| {
                dialog_headline(ui, &palette, "Discard changes?");
                dialog_body(ui, &palette, "The edits will be lost.");
                let row = dialog_actions(ui, |ui| {
                    button(ui, &palette, ButtonKind::Text, None, "Discard");
                    button(ui, &palette, ButtonKind::Text, None, "Keep");
                });
                assert!((row.response.rect.height() - HEIGHT).abs() < 0.5);
            });
        });
    let discard = harness.get_by_label("Discard").rect();
    let keep = harness.get_by_label("Keep").rect();
    assert!(discard.left() > keep.right(), "{discard:?} {keep:?}");
}

#[test]
fn test_material_dialog_error_wraps_inside_the_dialog() {
    let palette = support_material::palette();
    let message = "The project folder could not be opened because it is outside \
                   every permitted root, so nothing was changed.";
    let harness = support_material::builder()
        .with_size(egui::vec2(320.0, 400.0))
        .build_ui(move |ui| {
            ui.set_width(240.0);
            let response = dialog_error(ui, &palette, message);
            assert!(response.rect.width() <= 240.5, "{:?}", response.rect);
        });
    let label = harness.get_by_label(message).rect();
    assert!(label.height() > 20.0, "a long error wraps: {label:?}");
}

/// Every dialog draws its error text through `material::dialog::dialog_error`,
/// so no dialog source paints text in the `error` role by hand.
#[test]
fn test_material_dialog_errors_use_the_shared_component() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dialogs");
    let mut offenders = Vec::new();
    let mut stack = vec![dir];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src/dialogs") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            for (number, line) in source.lines().enumerate() {
                if line.contains("colored_label(rgb(palette.m3.error)")
                    || line.contains(".color(rgb(palette.m3.error))")
                    || line.contains(".color(crate::palette::rgb(palette.m3.error))")
                {
                    offenders.push(format!("{}:{}", path.display(), number + 1));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "hand-styled error text: {offenders:?}"
    );
}

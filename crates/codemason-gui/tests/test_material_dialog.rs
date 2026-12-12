//! Tests for `codemason_gui::material::dialog`: the dialog surface, and the
//! action row's height and right-to-left order.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::button::{ButtonKind, HEIGHT, button};
use codemason_gui::material::dialog::{
    dialog_actions, dialog_body, dialog_error, dialog_frame, dialog_headline, dialog_headline_close,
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

/// A bounded error scrolls in place: whatever follows it starts no lower
/// than the bound, however long the message.
#[test]
fn test_material_dialog_bounded_error_scrolls_within_its_height() {
    use codemason_gui::material::dialog::{ERROR_MAX_HEIGHT, dialog_error_bounded};
    let palette = support_material::palette();
    let message = "refused value ".repeat(200);
    let harness = support_material::builder()
        .with_size(egui::vec2(320.0, 800.0))
        .build_ui(move |ui| {
            ui.set_width(240.0);
            dialog_error_bounded(ui, &palette, "error", &message);
            ui.label("after");
        });
    let after = harness.get_by_label("after").rect();
    assert!(
        after.top() <= ERROR_MAX_HEIGHT + 40.0,
        "the next widget follows the bound: {after:?}"
    );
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

/// A dismissable headline puts one close ("X") button at the row's right edge
/// and keeps the title to one line, so a long title is cut there instead of
/// pushing the button out of the dialog.
#[test]
fn test_material_dialog_closable_headline_keeps_one_close_at_the_right() {
    let palette = support_material::palette();
    let title = "Research report: a-research-item-name-long-enough-to-run-past-the-dialog";
    // The row the headline drew, filled in by the closure and read after it.
    let row = std::rc::Rc::new(std::cell::Cell::new(None::<egui::Rect>));
    let drawn = std::rc::Rc::clone(&row);
    let harness = support_material::builder()
        .with_size(egui::vec2(480.0, 400.0))
        .build_ui(move |ui| {
            ui.set_width(320.0);
            let room = ui.available_rect_before_wrap();
            let closed = dialog_headline_close(ui, &palette, title, "Close");
            assert!(!closed, "nothing clicked the button");
            let row = ui.min_rect();
            // The long title is cut at the room it was given: it never widens
            // the row past the dialog.
            assert!(
                row.width() <= room.width() + 0.5,
                "the headline stays inside the dialog: {row:?} in {room:?}"
            );
            drawn.set(Some(row));
        });
    let row = row.get().expect("the headline row");
    let close = harness.get_by_label("Close").rect();
    assert!(
        (close.width() - codemason_gui::material::icon_button::SIZE).abs() < 0.5,
        "the close button is the icon button's square: {close:?}"
    );
    // The button opens the row: it is one line high, not a block of wrapped
    // title above it.
    assert!(
        (row.top() - close.top()).abs() < 0.5,
        "the close is the headline's first line: {close:?} in {row:?}"
    );
    // It is the row's last item, against its right edge, with the title to its
    // left.
    assert!(
        (row.right() - close.right()).abs() < 0.5,
        "the close sits at the row's right edge: {close:?} in {row:?}"
    );
    assert!(
        close.left() > row.left(),
        "the title has the room to its left: {close:?} in {row:?}"
    );
}

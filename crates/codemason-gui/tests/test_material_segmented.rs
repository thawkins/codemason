//! Tests for `codemason_gui::material::segmented`: a click selects its
//! segment and marks the row changed, and every segment is 40 points high.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::segmented::{
    HEIGHT, SegmentMark, segmented_buttons, segmented_buttons_with,
};
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn test_material_segmented_click_selects_and_marks_changed() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, state: &mut (usize, u32)| {
            if segmented_buttons(ui, &palette, &["Unified", "Split"], &mut state.0).changed() {
                state.1 += 1;
            }
        },
        (0, 0),
    );
    for label in ["Unified", "Split"] {
        let rect = harness.get_by_label(label).rect();
        assert!((rect.height() - HEIGHT).abs() < 0.5, "{label}");
    }
    assert_eq!(
        harness.get_by_label("Unified").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    harness.get_by_label("Split").click();
    harness.run();
    assert_eq!(*harness.state(), (1, 1));
    // Clicking the selected segment changes nothing.
    harness.get_by_label("Split").click();
    harness.run();
    assert_eq!(*harness.state(), (1, 1));
}

/// The width of segment `label` when the row is drawn with `mark`.
fn segment_width(mark: SegmentMark, label: &str) -> f32 {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut usize| {
            segmented_buttons_with(ui, &palette, &["Codex", "Claude"], selected, mark);
        },
        0,
    );
    harness.get_by_label(label).rect().width()
}

#[test]
fn test_material_segmented_highlight_mark_leaves_out_the_check() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut usize| {
            segmented_buttons_with(
                ui,
                &palette,
                &["Codex", "Claude"],
                selected,
                SegmentMark::Highlight,
            );
        },
        0,
    );
    harness.get_by_label("Claude").click();
    harness.run();
    assert_eq!(*harness.state(), 1);
    assert_eq!(
        harness.get_by_label("Claude").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    // No room is kept for a check icon: 18 pt icon plus 8 pt gap.
    let check = segment_width(SegmentMark::Check, "Codex");
    let highlight = segment_width(SegmentMark::Highlight, "Codex");
    assert!(
        (check - highlight - 26.0).abs() < 0.5,
        "{check} vs {highlight}"
    );
}

/// R-43: a segmented field is labelled as an outlined field is - its label in
/// the field label's size, above the segments - with supporting text under.
#[test]
fn test_material_segmented_field_is_labelled_above_with_supporting_text_below() {
    use codemason_gui::material::segmented::{FIELD_LABEL_SIZE, segmented_field};
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut usize| {
            segmented_field(
                ui,
                &palette,
                "Open access",
                &["Default", "On", "Off"],
                selected,
                Some("Prefer open-access sources"),
            );
        },
        0,
    );
    let label = harness
        .get_by_role_and_label(egui::accesskit::Role::Label, "Open access")
        .rect();
    let segment = harness.get_by_label("On").rect();
    let supporting = harness.get_by_label("Prefer open-access sources").rect();
    assert!(
        label.bottom() <= segment.top() + 0.5,
        "{label:?} {segment:?}"
    );
    assert!(segment.bottom() <= supporting.top() + 0.5);
    // The label is taller than 11 pt hint text: it is drawn at the field
    // label's size.
    const { assert!(FIELD_LABEL_SIZE > 11.0) };
    assert!(
        label.height() > supporting.height(),
        "{} vs {}",
        label.height(),
        supporting.height()
    );
}

/// A segmented field's options are one radio group named by the field's
/// label, so assistive technology says which setting "On" and "Off" belong to.
#[test]
fn test_material_segmented_field_names_its_radio_group() {
    use codemason_gui::material::segmented::segmented_field;
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut usize| {
            segmented_field(
                ui,
                &palette,
                "Open access",
                &["Default", "On", "Off"],
                selected,
                None,
            );
        },
        0,
    );
    harness.get_by_role_and_label(egui::accesskit::Role::RadioGroup, "Open access");
}

/// The keyboard can be given to a segment by its id, and the segment that has it
/// shows the focus ring over the row's outline.
#[test]
fn test_material_segmented_segment_with_the_keyboard_has_the_focus_ring() {
    use codemason_gui::material::segmented::segment_id;
    let palette = support_material::palette();
    let ring = codemason_gui::palette::rgb(palette.m3.secondary);
    let mut harness = support_material::builder().build_ui_state(
        move |ui, is_given: &mut bool| {
            if *is_given {
                let id = segment_id(ui, 1);
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            segmented_buttons(ui, &palette, &["Edit", "Run"], &mut 0);
        },
        false,
    );
    // The outline of the row and the rings, in the order of painting.
    let strokes = |harness: &egui_kittest::Harness<'_, bool>| -> Vec<(egui::Color32, egui::Rect)> {
        let shapes = harness.output().shapes.iter();
        shapes
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.stroke.width > 0.0 => {
                    Some((rect.stroke.color, rect.rect))
                }
                _ => None,
            })
            .collect()
    };
    assert!(strokes(&harness).iter().all(|(colour, _)| *colour != ring));

    *harness.state_mut() = true;
    harness.run();
    assert!(harness.get_by_label("Run").accesskit_node().is_focused());
    let run = harness.get_by_label("Run").rect();
    let (colour, last) = *strokes(&harness).last().expect("a stroke");
    assert_eq!(colour, ring, "on top");
    assert!(last.contains_rect(run) && last.left() > run.left() - 8.0);
}

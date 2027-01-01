//! Tests for `codemason_gui::material::card`: each kind's fill, border and
//! shadow, the shared corner radius, and the surface `paint_card` draws for a
//! caller that lays its own content out.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::card::{
    BUBBLE_INSET, BubbleRole, CardKind, card_frame, chat_bubble, corner_radius, labelled_box,
    padding, paint_card,
};
use codemason_gui::metrics::radius;
use codemason_gui::palette::rgb;

#[test]
fn test_material_card_kinds_have_their_fill_border_and_shadow() {
    let palette = support_material::palette();
    let m3 = palette.m3;
    let elevated = card_frame(CardKind::Elevated, &palette);
    assert_eq!(elevated.fill, rgb(m3.surface_container_low));
    assert_ne!(elevated.shadow, egui::Shadow::NONE);
    let filled = card_frame(CardKind::Filled, &palette);
    assert_eq!(filled.fill, rgb(m3.surface_container_highest));
    assert_eq!(filled.shadow, egui::Shadow::NONE);
    let outlined = card_frame(CardKind::Outlined, &palette);
    assert_eq!(outlined.fill, rgb(m3.surface));
    assert_eq!(outlined.stroke.color, rgb(m3.outline_variant));
    for kind in [CardKind::Elevated, CardKind::Filled, CardKind::Outlined] {
        assert_eq!(
            card_frame(kind, &palette).corner_radius,
            egui::CornerRadius::same(radius::MD),
            "{kind:?}"
        );
    }
}

#[test]
fn test_material_card_paint_card_draws_the_frames_surface() {
    // `paint_card` is `card_frame`'s surface without the Frame, so a component
    // that lays its own content out gets the same fill, corners and border.
    let palette = support_material::palette();
    assert_eq!(corner_radius(), egui::CornerRadius::same(radius::MD));
    assert_eq!(
        padding(),
        f32::from(codemason_gui::material::card::PADDING),
        "the inset matches the frame's"
    );
    // The card's own rectangle, far from the origin so a default rect cannot
    // stand in for it.
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(120.0, 60.0));
    for kind in [CardKind::Filled, CardKind::Outlined] {
        let frame = card_frame(kind, &palette);
        let harness = support_material::builder().build_ui(move |ui| {
            paint_card(ui, kind, &palette, rect);
        });
        // The rounded rects the card painted, in draw order: the fill first,
        // then the border when the kind has one.
        let painted: Vec<(egui::Stroke, egui::CornerRadius, egui::Color32)> = harness
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if shape.rect == rect => {
                    Some((shape.stroke, shape.corner_radius, shape.fill))
                }
                _ => None,
            })
            .collect();
        let fill = painted
            .iter()
            .find(|(_, _, fill)| *fill == frame.fill)
            .unwrap_or_else(|| panic!("{kind:?} paints its fill: {painted:?}"));
        assert_eq!(fill.1, frame.corner_radius, "{kind:?}");
        match kind {
            CardKind::Outlined => {
                let border = painted
                    .iter()
                    .find(|(stroke, _, _)| stroke.color == frame.stroke.color && stroke.width > 0.0)
                    .unwrap_or_else(|| panic!("the outlined card paints its border: {painted:?}"));
                assert_eq!(border.1, frame.corner_radius);
            }
            // A filled card has no border to paint.
            CardKind::Filled | CardKind::Elevated => {
                assert!(
                    painted
                        .iter()
                        .all(|(stroke, _, _)| *stroke == egui::Stroke::NONE),
                    "{kind:?} paints no border: {painted:?}"
                );
            }
        }
    }
}

#[test]
fn test_material_card_chat_bubbles_tell_the_roles_apart() {
    let palette = support_material::palette();
    let m3 = palette.m3;
    let user = chat_bubble(BubbleRole::User, &palette);
    let assistant = chat_bubble(BubbleRole::Assistant, &palette);
    assert_eq!(user.fill, rgb(m3.secondary_container));
    assert_eq!(assistant.fill, rgb(m3.surface_container_high));
    assert_ne!(user.fill, assistant.fill);
    assert_eq!(user.outer_margin.left, BUBBLE_INSET);
    assert_eq!(assistant.outer_margin.left, 0);
    assert_eq!(user.corner_radius, egui::CornerRadius::same(radius::MD));
}

/// The label stands in a gap of the top border, and the content inside the border.
#[test]
fn test_material_card_labelled_box_has_its_label_in_the_border() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let shown = labelled_box(ui, &palette, "Add", |ui| ui.label("inside").rect);
        let border = shown.response.rect;
        assert!(
            border.contains_rect(shown.inner),
            "{border} {}",
            shown.inner
        );
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("border"), border));
    });
    let border = harness
        .ctx
        .data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("border")))
        .expect("drawn");
    let shapes = &harness.output().shapes;
    let at = shapes.iter().position(|it| match &it.shape {
        egui::Shape::Text(text) => text.galley.text() == "Add",
        _ => false,
    });
    let at = at.expect("the label is drawn");
    let label = shapes[at].shape.visual_bounding_rect();
    assert!(label.y_range().contains(border.top()), "{label} {border}");
    let egui::Shape::Rect(gap) = &shapes[at - 1].shape else {
        panic!("no gap before the label");
    };
    assert!(gap.rect.contains_rect(label), "{} {label}", gap.rect);
}

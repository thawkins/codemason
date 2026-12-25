//! Tests for `codemason_gui::material::rating`: a rating is set by the pointer
//! and by the keyboard, is one Tab stop, and says its value.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::rating::rating;
use egui::Key;
use egui::accesskit::{Action, ActionRequest, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A rating of 1 to 5 labelled "Price" between two buttons.
fn harness(value: u8) -> Harness<'static, u8> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 160.0))
        .build_ui_state(
            move |ui, value: &mut u8| {
                let _ = ui.button("before");
                let id = egui::Id::unique("price");
                rating(ui, &palette, id, "Price", 5, value);
                let _ = ui.button("after");
            },
            value,
        );
    harness.run();
    harness
}

#[test]
fn test_material_rating_is_set_by_a_click_on_a_star() {
    let mut harness = harness(2);
    let rect = harness.get_by_role_and_label(Role::Slider, "Price").rect();
    for star in [5_u8, 1, 4] {
        let across = (f32::from(star) - 0.5) / 5.0;
        let pos = rect.lerp_inside(egui::vec2(across, 0.5));
        harness.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.run();
        assert_eq!(*harness.state(), star);
    }
}

#[test]
fn test_material_rating_is_set_by_the_arrows_within_its_range() {
    let mut harness = harness(4);
    harness.get_by_label("before").focus();
    harness.run();
    harness.key_press(Key::Tab);
    harness.run();
    for (key, expected) in [
        (Key::ArrowRight, 5),
        (Key::ArrowRight, 5),
        (Key::ArrowLeft, 4),
        (Key::ArrowDown, 3),
        (Key::ArrowUp, 4),
        (Key::Home, 1),
        (Key::ArrowLeft, 1),
        (Key::End, 5),
    ] {
        harness.key_press(key);
        harness.run();
        assert_eq!(*harness.state(), expected, "{key:?}");
    }
    // One Tab stop, however many stars.
    harness.key_press(Key::Tab);
    harness.run();
    assert!(harness.get_by_label("after").is_focused());
}

#[test]
fn test_material_rating_says_its_value() {
    let mut harness = harness(3);
    let node = harness.get_by_role_and_label(Role::Slider, "Price");
    let node = node.accesskit_node();
    assert_eq!(node.value().as_deref(), Some("3 of 5"));
    assert_eq!(node.numeric_value(), Some(3.0));
    assert_eq!(node.min_numeric_value(), Some(1.0));
    assert_eq!(node.max_numeric_value(), Some(5.0));
    // What a screen reader sends to change it.
    harness.event(egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Increment,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: node.locate().0,
        data: None,
    }));
    harness.run();
    assert_eq!(*harness.state(), 4);
}

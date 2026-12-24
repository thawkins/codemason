//! Tests for `codemason_gui::material::select`: the field, its menu and the
//! choice it reports.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::select::{MIN_WIDTH, select};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The options every test offers, and the field's label.
const OPTIONS: [&str; 3] = ["general", "build", "plan"];
const LABEL: &str = "Agent";

/// A window showing one select over [`OPTIONS`], holding `selected`.
fn rig(selected: usize) -> Harness<'static, usize> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                let id = ui.make_persistent_id("material_select_test");
                select(ui, &palette, id, LABEL, &OPTIONS, selected);
            },
            selected,
        );
    harness.run();
    harness
}

#[test]
fn test_material_select_names_its_value_and_is_a_field_high() {
    let harness = rig(1);
    let node = harness.get_by_role_and_label(Role::ComboBox, LABEL);
    let rect = node.rect();
    assert!(
        rect.height() > MIN_WIDTH / 4.0,
        "the field is as tall as a field, not as one line: {rect:?}"
    );
    // A screen reader is told the chosen option as the field's value, because a
    // combo box has no selected state of its own to carry it.
    assert_eq!(
        node.accesskit_node().value(),
        Some("build".to_string()),
        "the field shows the option it holds"
    );
}

#[test]
fn test_material_select_opens_its_menu_and_reports_the_choice() {
    let mut harness = rig(0);
    harness.get_by_role_and_label(Role::ComboBox, LABEL).click();
    harness.run();
    // The open menu lists every option, so the field offers exactly its set.
    for option in OPTIONS {
        harness.get_by_role_and_label(Role::MenuItem, option);
    }
    harness
        .get_by_role_and_label(Role::MenuItem, "plan")
        .click();
    harness.run();
    assert_eq!(*harness.state(), 2, "the click chose the third option");
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, LABEL)
            .accesskit_node()
            .value(),
        Some("plan".to_string()),
        "the field shows what was chosen"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::MenuItem, "plan")
            .is_none(),
        "choosing closes the menu"
    );
}

#[test]
fn test_material_select_opens_on_enter_and_esc_closes_only_the_menu() {
    let mut harness = rig(0);
    harness.get_by_role_and_label(Role::ComboBox, LABEL).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, "build");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::MenuItem, "build")
            .is_none(),
        "Esc closes the menu"
    );
    assert_eq!(*harness.state(), 0, "closing the menu chooses nothing");
}

/// Which menu item has the focus.
fn focused_item<S>(harness: &Harness<'_, S>) -> Option<String> {
    let items = harness.query_all_by_role(Role::MenuItem);
    items
        .filter(|item| item.is_focused())
        .find_map(|item| item.accesskit_node().label())
}

#[test]
fn test_material_select_is_used_with_the_keyboard_alone() {
    let mut harness = rig(1);
    let field = |harness: &Harness<'static, usize>| {
        harness
            .get_by_role_and_label(Role::ComboBox, LABEL)
            .is_focused()
    };
    harness.get_by_role_and_label(Role::ComboBox, LABEL).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(focused_item(&harness).as_deref(), Some("build"), "chosen");
    for (key, expected) in [
        (egui::Key::ArrowDown, "plan"),
        (egui::Key::ArrowDown, "plan"),
        (egui::Key::ArrowUp, "build"),
        (egui::Key::ArrowUp, "general"),
        (egui::Key::ArrowUp, "general"),
    ] {
        harness.key_press(key);
        harness.run();
        assert_eq!(focused_item(&harness).as_deref(), Some(expected));
    }
    // Tab goes round, and does not reach what the menu covers.
    let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    for (modifiers, expected) in [
        (none, "build"),
        (none, "plan"),
        (none, "general"),
        (shift, "plan"),
        (shift, "build"),
    ] {
        harness.key_press_modifiers(modifiers, egui::Key::Tab);
        harness.run();
        assert_eq!(focused_item(&harness).as_deref(), Some(expected));
    }
    // To leave the menu leads back to the field, and changes nothing.
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(focused_item(&harness), None, "Escape closes the menu");
    assert!(field(&harness));
    assert_eq!(*harness.state(), 1);
    harness.key_press(egui::Key::Space);
    harness.run();
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*harness.state(), 2);
    assert!(field(&harness), "a choice leads back too");
}

#[test]
fn test_material_select_scrolls_a_long_menu() {
    let palette = support_material::palette();
    let options: Vec<String> = (0..60).map(|n| format!("agent-{n}")).collect();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 400.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                let options: Vec<&str> = options.iter().map(String::as_str).collect();
                let id = egui::Id::unique("long_select");
                select(ui, &palette, id, LABEL, &options, selected);
            },
            40,
        );
    harness.run();
    harness.get_by_role_and_label(Role::ComboBox, LABEL).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run_steps(30);
    let in_sight = |harness: &Harness<'_, usize>, label: &str| {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0));
        let item = harness.get_by_role_and_label(Role::MenuItem, label);
        assert!(
            window.contains_rect(item.rect()),
            "{label}: {:?}",
            item.rect()
        );
    };
    in_sight(&harness, "agent-40");
    for _ in 0..19 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(30);
    }
    in_sight(&harness, "agent-59");
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*harness.state(), 59);
}

#[test]
fn test_material_select_cuts_a_long_value_before_the_chevron() {
    let palette = support_material::palette();
    let long = "a value that is far too long for the field that shows it";
    let harness = support_material::builder()
        .with_size(egui::vec2(220.0, 120.0))
        .build_ui(move |ui| {
            let id = ui.make_persistent_id("material_select_long");
            select(ui, &palette, id, LABEL, &[long], &mut 0);
        });
    let field = harness.get_by_role(Role::ComboBox);
    let value = harness.output().shapes.iter().find_map(|clipped| {
        let egui::Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let rect = text.galley.rect.translate(text.pos.to_vec2());
        (text.galley.text() == long).then_some(rect)
    });
    let value = value.expect("the value is drawn");
    assert!(value.right() < field.rect().right() - 30.0, "{value}");
    assert_eq!(field.accesskit_node().value().as_deref(), Some(long));
}

/// The focus ring goes around the field, but not through its label.
#[test]
fn test_material_select_draws_its_whole_label_over_the_focus_ring() {
    let palette = support_material::palette();
    let ring = codemason_gui::palette::rgb(palette.m3.secondary);
    let mut harness = rig(1);
    harness.get_by_role_and_label(Role::ComboBox, LABEL).focus();
    harness.run();
    let output = harness.output();
    let shapes: Vec<&egui::Shape> = output.shapes.iter().map(|shape| &shape.shape).collect();
    let is_ring = |shape: &&egui::Shape| match shape {
        egui::Shape::Rect(rect) => rect.stroke.color == ring && rect.stroke.width > 0.0,
        _ => false,
    };
    let ring_at = shapes.iter().position(is_ring).expect("the focus ring");
    let ring_top = shapes[ring_at].visual_bounding_rect().top();
    let label = shapes
        .iter()
        .position(|shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == LABEL))
        .expect("the label");
    let text = shapes[label].visual_bounding_rect();
    assert!(
        text.top() < ring_top + 3.0,
        "they meet: {text:?} {ring_top}"
    );
    // Between the two: what clears the ring behind the label.
    assert!(ring_at < label, "the label is drawn over the ring");
    let is_cleared = shapes[ring_at + 1..label].iter().any(|shape| match shape {
        egui::Shape::Rect(rect) => {
            rect.fill.is_opaque()
                && rect.rect.top() <= ring_top
                && rect.rect.left() <= text.left()
                && rect.rect.right() >= text.right()
        }
        _ => false,
    });
    assert!(is_cleared, "the ring is cut where the label is");
}

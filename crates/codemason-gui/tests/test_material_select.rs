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

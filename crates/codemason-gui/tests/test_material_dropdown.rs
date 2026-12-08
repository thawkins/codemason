//! Tests for `codemason_gui::material::dropdown`: the box, the entry it shows,
//! the menu it opens and the choice it reports.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::dropdown::{HEIGHT, dropdown, dropdown_with_id};
use codemason_gui::material::text_field;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

/// The entries a dropdown of depths offers.
const DEPTHS: [&str; 3] = ["shallow", "standard", "deep"];

#[test]
fn test_material_dropdown_shows_the_selected_entry_in_a_text_field_tall_box() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                let field = dropdown(
                    ui,
                    &palette,
                    "Depth",
                    &DEPTHS,
                    selected,
                    Some("shallow | standard | deep"),
                    false,
                );
                assert!((field.rect.height() - HEIGHT).abs() < 0.5);
            },
            1,
        );
    harness.run();
    // The box is a combo box named by its label, and it reports the entry it
    // shows rather than the index it holds.
    let field = harness.get_by_role_and_label(Role::ComboBox, "Depth");
    assert_eq!(field.value().as_deref(), Some("standard"));
    assert!(
        harness.query_by_label("shallow").is_none(),
        "the other entries are offered in the menu, not in the box"
    );
    assert_eq!(HEIGHT, text_field::HEIGHT, "a form of both lines up");
}

#[test]
fn test_material_dropdown_offers_every_entry_and_reports_the_choice() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                dropdown(ui, &palette, "Depth", &DEPTHS, selected, None, false);
            },
            1,
        );
    harness.run();
    assert_eq!(*harness.state(), 1, "the default is preselected");
    harness
        .get_by_role_and_label(Role::ComboBox, "Depth")
        .click();
    harness.run();
    // A closed dropdown offered nothing; an open one offers every entry, the
    // selected one included.
    for entry in DEPTHS {
        harness.get_by_role_and_label(Role::MenuItem, entry);
    }
    harness
        .get_by_role_and_label(Role::MenuItem, "deep")
        .click();
    harness.run();
    assert_eq!(*harness.state(), 2, "the chosen entry's index");
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, "Depth")
            .value()
            .as_deref(),
        Some("deep"),
        "and the box shows it"
    );
    assert!(
        harness.query_by_label("shallow").is_none(),
        "choosing closes the menu"
    );
}

#[test]
fn test_material_dropdown_with_no_entries_opens_nothing() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                dropdown(ui, &palette, "Nothing", &[], selected, None, false);
            },
            0,
        );
    harness.run();
    let field = harness.get_by_role_and_label(Role::ComboBox, "Nothing");
    assert_eq!(field.value().as_deref(), Some(""), "no entry to show");
    field.click();
    harness.run();
    assert_eq!(*harness.state(), 0, "nothing to choose");
}

#[test]
fn test_material_dropdown_with_id_keeps_two_of_one_label_apart() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .build_ui_state(
            move |ui, chosen: &mut (usize, usize)| {
                dropdown_with_id(
                    ui,
                    &palette,
                    egui::Id::unique("first"),
                    "Choice",
                    &DEPTHS,
                    &mut chosen.0,
                    None,
                    false,
                );
                dropdown_with_id(
                    ui,
                    &palette,
                    egui::Id::unique("second"),
                    "Choice",
                    &DEPTHS,
                    &mut chosen.1,
                    None,
                    false,
                );
            },
            (0, 0),
        );
    harness.run();
    // Two boxes carrying one label: the second is the one further down, and
    // choosing from it leaves the first alone.
    let mut boxes: Vec<_> = harness
        .get_all_by_role_and_label(Role::ComboBox, "Choice")
        .collect();
    assert_eq!(boxes.len(), 2);
    let second = boxes.pop().expect("the second box");
    second.click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "deep")
        .click();
    harness.run();
    assert_eq!(*harness.state(), (0, 2), "only the clicked box changed");
}

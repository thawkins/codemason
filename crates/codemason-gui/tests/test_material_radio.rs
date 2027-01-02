//! Tests for `codemason_gui::material::radio`: one button, and the group that
//! keeps exactly one of them on.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::radio::{HEIGHT, radio, radio_group, radio_group_each};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The options the group offers, and the group's label.
const OPTIONS: [&str; 3] = ["Repeat every", "Once, at a time", "Repeat from a start"];
const GROUP: &str = "Schedule";

/// A window showing one [`radio_group`] over [`OPTIONS`].
fn rig(selected: usize) -> Harness<'static, usize> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui_state(
            move |ui, selected: &mut usize| {
                radio_group(ui, &palette, GROUP, &OPTIONS, selected);
            },
            selected,
        );
    harness.run();
    harness
}

#[test]
fn test_material_radio_group_names_its_options_and_the_group() {
    let harness = rig(0);
    // The group carries the options' shared name, so a reader is told which
    // choice the buttons belong to.
    harness.get_by_role_and_label(Role::RadioGroup, GROUP);
    for option in OPTIONS {
        let rect = harness
            .get_by_role_and_label(Role::RadioButton, option)
            .rect();
        assert!(
            (rect.height() - HEIGHT).abs() < 0.5,
            "{option} is one row high: {rect:?}"
        );
    }
}

#[test]
fn test_material_radio_group_selects_one_option_and_keeps_one_on() {
    let mut harness = rig(0);
    harness
        .get_by_role_and_label(Role::RadioButton, OPTIONS[2])
        .click();
    harness.run();
    assert_eq!(*harness.state(), 2, "the click chose the third option");
    // One button is on: choosing another takes the mark off the first.
    let mut on: Vec<&str> = Vec::new();
    for option in OPTIONS {
        if harness
            .get_by_role_and_label(Role::RadioButton, option)
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
        {
            on.push(option);
        }
    }
    assert_eq!(on, vec![OPTIONS[2]], "exactly the chosen option is on");
}

#[test]
fn test_material_radio_alone_reports_its_state_and_clicks() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui_state(
            move |ui, selected: &mut bool| {
                if radio(ui, &palette, *selected, "Only option").clicked() {
                    *selected = !*selected;
                }
            },
            false,
        );
    harness.run();
    assert!(!*harness.state());
    harness.get_by_label("Only option").click();
    harness.run();
    assert!(*harness.state(), "a click selects the button");
}

#[test]
fn test_material_radio_group_hands_every_button_to_its_caller() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui_state(
            move |ui, heights: &mut Vec<f32>| {
                let seen = std::cell::RefCell::new(Vec::new());
                radio_group_each(ui, &palette, GROUP, &OPTIONS, &mut 0, |_, button| {
                    seen.borrow_mut().push(button.rect.height());
                });
                *heights = seen.into_inner();
            },
            Vec::new(),
        );
    harness.run();
    assert_eq!(harness.state().as_slice(), [HEIGHT; 3]);
}

/// Half an option can look like another one.
#[test]
fn test_material_radio_wraps_a_long_label() {
    let palette = support_material::palette();
    let long = "the stable channel, which everybody gets at once and ".repeat(3);
    let label = long.clone();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui(move |ui| {
            radio(ui, &palette, false, &label);
        });
    harness.run();
    let row = harness
        .get_by_role_and_label(Role::RadioButton, &long)
        .rect();
    assert!(row.height() > HEIGHT * 1.5, "{row:?}");
    assert!(row.right() <= 320.0, "{row:?}");
}

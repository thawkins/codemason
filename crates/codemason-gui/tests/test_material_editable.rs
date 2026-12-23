//! Tests for `codemason_gui::material::editable`: the chip input commits
//! typed values as chips and removes them, and the inline-edit list adds,
//! edits and removes rows.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::editable::{
    chip_input, editable_lines, editable_list, remove_label, row_label,
};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

/// A harness drawing a chip input labelled "Tags" over its state.
fn chip_harness(values: Vec<String>) -> egui_kittest::Harness<'static, Vec<String>> {
    let palette = support_material::palette();
    support_material::builder()
        .with_size(egui::vec2(420.0, 200.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                chip_input(ui, &palette, egui::Id::unique("tags"), "Tags", values, None);
            },
            values,
        )
}

#[test]
fn test_material_chip_input_commits_on_comma_and_enter() {
    let mut harness = chip_harness(Vec::new());
    let field = harness.get_by_role_and_label(Role::TextInput, "Tags");
    field.focus();
    field.type_text("rust, gui");
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["rust".to_string()],
        "a comma commits"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["rust".to_string(), "gui".to_string()],
        "Enter commits the rest"
    );
    // A duplicate is not added twice.
    harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .type_text("rust,");
    harness.run();
    assert_eq!(harness.state().len(), 2);
}

/// Chips go on to the next row at the end of one, and a name longer than a row
/// is cut, so neither pushes the field or what is around it wider.
#[test]
fn test_material_chip_input_wraps_and_caps_its_chips() {
    let mut values: Vec<String> = (1..=14).map(|n| format!("Kettle {n}")).collect();
    values.push("a very long name ".repeat(20).trim().to_string());
    let mut harness = chip_harness(values.clone());
    harness.set_size(egui::vec2(420.0, 600.0));
    harness.run();
    let field = harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .rect();
    let mut rows = Vec::new();
    // The harness draws in 420 points with a margin of 8.
    for value in &values {
        let chip = harness.get_by_label(value).rect();
        let remove = harness.get_by_label(&remove_label(value)).rect();
        assert!(chip.left() >= 7.5, "{value}: {chip:?}");
        assert!(remove.right() <= 412.5, "{value}: {remove:?}");
        assert!(chip.right() <= remove.left() + 0.5, "{value}");
        rows.push(chip.top());
    }
    rows.dedup();
    assert!(rows.len() > 3 && rows.is_sorted(), "{rows:?}");
    // Chips of one row are level, so a row's place occurs once.
    assert!(
        rows.windows(2).all(|pair| pair[1] - pair[0] > 30.0),
        "{rows:?}"
    );
    assert!(field.right() <= 412.5, "{field:?}");
}

#[test]
fn test_material_chip_input_removes_by_button_and_backspace() {
    let mut harness = chip_harness(vec!["a".to_string(), "b".to_string(), "c".to_string()]);
    harness.get_by_label(&remove_label("b")).click();
    harness.run();
    assert_eq!(harness.state(), &vec!["a".to_string(), "c".to_string()]);
    harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .focus();
    harness.run();
    harness.key_press(egui::Key::Backspace);
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["a".to_string()],
        "Backspace on empty"
    );
}

#[test]
fn test_material_chip_input_commits_when_focus_leaves() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 240.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                chip_input(ui, &palette, egui::Id::unique("tags"), "Tags", values, None);
                let _ = ui.button("Create");
            },
            Vec::new(),
        );
    let field = harness.get_by_role_and_label(Role::TextInput, "Tags");
    field.focus();
    field.type_text("pending");
    harness.run();
    assert_eq!(harness.state(), &Vec::<String>::new());
    harness.get_by_label("Create").click();
    harness.run();
    assert_eq!(harness.state(), &vec!["pending".to_string()]);
}

#[test]
fn test_material_editable_list_adds_edits_and_removes_rows() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 400.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                editable_list(
                    ui,
                    &palette,
                    egui::Id::unique("queries"),
                    "Query",
                    "Add a query",
                    values,
                    300.0,
                );
            },
            vec!["tokio".to_string(), "smol".to_string()],
        );
    let add = harness.get_by_role_and_label(Role::TextInput, "Add a query");
    add.focus();
    add.type_text("glommio");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(harness.state().len(), 3);
    assert_eq!(harness.state()[2], "glommio");

    let first_label = row_label("Query", 0);
    let first = harness.get_by_role_and_label(Role::TextInput, &first_label);
    first.focus();
    first.type_text(" runtime");
    harness.run();
    assert_eq!(harness.state()[0], "tokio runtime");

    harness.get_by_label(&remove_label("smol")).click();
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["tokio runtime".to_string(), "glommio".to_string()]
    );
}

#[test]
fn test_material_editable_lines_keeps_an_emptied_row_until_it_is_left() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 400.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                editable_lines(
                    ui,
                    &palette,
                    egui::Id::unique("pinned"),
                    "Source",
                    "Add a source",
                    text,
                    300.0,
                );
                let _ = ui.button("Save");
            },
            "a\nb".to_string(),
        );
    let first_label = row_label("Source", 0);
    let first = harness.get_by_role_and_label(Role::TextInput, &first_label);
    first.focus();
    harness.run();
    harness.key_press(egui::Key::Backspace);
    harness.run();
    assert_eq!(harness.state(), "b", "the blank line is not written");
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, &row_label("Source", 1))
            .is_some(),
        "the emptied row stays while it is edited"
    );
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(harness.state(), "b");
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, &row_label("Source", 1))
            .is_none(),
        "leaving the empty row removes it"
    );
}
